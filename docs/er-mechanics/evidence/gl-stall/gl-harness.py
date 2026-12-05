"""Golden Land then-R2 f68 harness: one FollowupForm of one key, counters, per-distance progress.

    python3 h.py --scripts DIR --key key [--name 'Golden Land'] [--every N] [--cap-min M] [--mixup-only]
"""
import argparse, collections, importlib.util, json, math, os, sys, threading, time, _thread
ap = argparse.ArgumentParser()
ap.add_argument('--scripts', required=True)
ap.add_argument('--key', default='skill:213:040000:then-r2-040010-f68')
ap.add_argument('--name', default='Golden Land')
ap.add_argument('--every', type=int, default=1)
ap.add_argument('--cap-min', type=float, default=25)
ap.add_argument('--dump')
ap.add_argument('--tree', action='store_true')
ap.add_argument('--dists', default='')
ap.add_argument('--look-test', action='store_true')
ap.add_argument('--look-other', default='')
ap.add_argument('--look-split', type=float, default=None)
a = ap.parse_args()
sys.path.insert(0, a.scripts)
spec = importlib.util.spec_from_file_location('er_mechanics_attack_similarity', a.scripts + '/er-mechanics-attack-similarity.py')
M = importlib.util.module_from_spec(spec); sys.modules[spec.name] = M; spec.loader.exec_module(M)
import numpy as np
T0 = time.time()
def log(**r):
    r['t'] = round(time.time() - T0, 1); r['cpu'] = round(time.process_time(), 1)
    print(json.dumps(r, default=str), flush=True)
C = collections.Counter(); S = collections.defaultdict(float)
c = M.Context(dict(M.DEFAULT_STATS_DICT) if hasattr(M, 'DEFAULT_STATS_DICT') else
              {k: int(v) for k, v in (p.split('=') for p in M.DEFAULT_STATS.split(','))}, builds=[])
A = c.A
log(kind='context', secs=round(time.time() - T0, 1), pairs=len(c.pairs))
jobs, _ = M.skill_candidates(c)
job = next(j for j in jobs if j['name'] == a.name)
x = None
for r in M.skill_job(c, job):
    if r.get('key') == a.key:
        x = M.profile_inputs(r); break
assert x is not None, 'key not found'
bursts = M._geo_bursts(x['geo'])
log(kind='inputs', press=x['press'], delays=list(map(float, x['delays'])),
    bursts=[[(round(float(g['T'].min()), 1), round(float(g['T'].max()), 1), 'HOMING' in g) for g in gs] for gs, _ in bursts])

def wrap(obj, name, tag, keyf=None):
    f = getattr(obj, name)
    def w(*args, **kw):
        t = time.perf_counter()
        try:
            return f(*args, **kw)
        finally:
            C[tag] += 1; S[tag] += time.perf_counter() - t
            if keyf: keyf(args, kw)
    setattr(obj, name, w)
FM = A.FollowupModel
st_orig = FM._stage
def stage(self, fi, dist, floor, cut, cue, track=()):
    key = ('stage', fi, round(dist, 2), floor, cut, cue, A.track_key(track))
    if key in self._stages:
        C['stage_hit'] += 1
    else:
        C['stage_miss'] += 1; C[f'stage_miss_len{len(track)}'] += 1
    return st_orig(self, fi, dist, floor, cut, cue, track)
FM._stage = stage
late_orig = FM._late
def late(self, fi, dist, floor, cut, track=()):
    key = ('late', fi, round(dist, 2), floor, cut, A.track_key(track))
    C['late_hit' if key in self._stages else 'late_miss'] += 1
    if key not in self._stages: C[f'late_miss_len{len(track)}'] += 1
    return late_orig(self, fi, dist, floor, cut, track)
FM._late = late
wrap(FM, '_shape', 'shape')
wrap(FM, '_tab', 'tab')
wrap(FM, '_follow_presses', 'follow_presses')
for n in ('_touch_rows', '_touch_turned', '_homing_entries', 'fly_members', '_homing_many', '_homing_touch', '_carrier_touch'):
    if hasattr(A, n):
        wrap(A, n, n)
def tr_rows(args, kw):
    C['touch_rows_starts'] += len(np.atleast_1d(args[3]))
he = A._homing_entries
NOLEAST = [False]
_hm0 = A._homing_many
def _hm_count(g, dist, reqs):
    C['many_req_starts'] += sum(len(np.atleast_1d(s)) for _, s in reqs)
    C['many_req_moves'] += len(reqs)
    h0 = C['he_members']
    out = _hm0(g, dist, reqs)
    C['many_flown_members'] += C['he_members'] - h0
    return out
A._homing_many = _hm_count
def he2(part, reg, dist, moves, air, starts, *rest, **kw):
    C['he_members'] += sum(len(x) for x in starts) if isinstance(starts, list) else len(starts) * len(moves)
    C['he_moves'] += len(moves)
    if NOLEAST[0]:
        kw.pop('least', None)
    return he(part, reg, dist, moves, air, starts, *rest, **kw)
RT = A._RowsTable
_rt_read = RT._read
def _rt_read2(self, need):
    C['rows_reads'] += 1; C['rows_read_rows'] += len(need)
    return _rt_read(self, need)
RT._read = _rt_read2
if os.environ.get('GL_CHECK_ROWS'):
    _rt_first = RT.first
    def rows_first(self, starts, cuts):
        got = _rt_first(self, starts, cuts)
        if self.rows > 0:
            if not hasattr(self, '_whole'):
                self._whole = A._TouchTable(self.geoms, self.dist, self.move, self.lo,
                                            self.lo + A.DODGE_STEP * (self.rows - 1), self._stand())
            want = self._whole.first(starts, cuts)
            C['rows_check_calls'] += 1
            C['rows_check_starts'] += len(np.atleast_1d(starts))
            if not (np.array_equal(np.asarray(got[0]), np.asarray(want[0]))
                    and np.asarray(got[1]).tobytes() == np.asarray(want[1]).tobytes()):
                C['rows_check_mismatch'] += 1
                if C['rows_check_mismatch'] <= 5:
                    log(kind='rows_mismatch', got=[np.asarray(x).tolist()[:20] for x in got],
                        want=[np.asarray(x).tolist()[:20] for x in want])
        return got
    RT.first = rows_first
if os.environ.get('GL_CHECK_ALONE'):
    hm_a = A._homing_many
    def hm_alone(g, dist, reqs):
        t_ = time.perf_counter()
        got = hm_a(g, dist, reqs)
        S['many_new'] += time.perf_counter() - t_
        saved = dict(A._HOMING_READY)
        A._HOMING_READY.clear()
        t_ = time.perf_counter()
        try:
            want = [ht(g, dist, mv, s) for mv, s in reqs]
        finally:
            A._HOMING_READY.update(saved)
        S['many_alone'] += time.perf_counter() - t_
        C['alone_checked'] += 1
        C['alone_answers'] += len(want)
        C['alone_values'] += int(sum(len(np.atleast_1d(y)) for y in want))
        bad = sum(1 for x, y in zip(got, want) if np.asarray(x).tobytes() != np.asarray(y).tobytes())
        C['alone_mismatch'] += bad
        if bad and C['alone_mismatch'] <= 5:
            log(kind='alone_mismatch', got=[np.asarray(x).tolist()[:20] for x in got[:2]],
                want=[np.asarray(y).tolist()[:20] for y in want[:2]])
        return got
    A._homing_many = hm_alone
if os.environ.get('GL_CHECK_MANY'):
    hm = A._homing_many
    def hm_checked(g, dist, reqs):
        t_ = time.perf_counter()
        got = hm(g, dist, reqs)
        S['many_least'] += time.perf_counter() - t_
        NOLEAST[0] = True
        t_ = time.perf_counter()
        try:
            want = hm(g, dist, reqs)
        finally:
            NOLEAST[0] = False
        S['many_full'] += time.perf_counter() - t_
        C['many_checked'] += 1
        C['many_answers'] += len(want)
        bad = sum(1 for x, y in zip(got, want) if np.asarray(x).tobytes() != np.asarray(y).tobytes())
        C['many_mismatch'] += bad
        C['many_finite'] += int(sum(np.isfinite(y).sum() for y in want))
        C['many_values'] += int(sum(len(y) for y in want))
        if bad and C['many_mismatch'] <= 5:
            log(kind='mismatch', got=[np.asarray(x).tolist()[:20] for x in got[:2]], want=[np.asarray(y).tolist()[:20] for y in want[:2]])
        return got
    A._homing_many = hm_checked
A._homing_entries = he2
fm = A.fly_members
SEEN = {}
def fm2(*args, **kw):
    C['fly_calls'] += 1
    if os.environ.get('GL_TRAJ'):
        import hashlib
        n, fire, defender = args[2], args[3], args[5]
        T = fire + np.arange(0, 241) * 0.5
        x, z, v = defender(np.repeat(T[None, :], n, 0).ravel(), np.repeat(np.arange(n), len(T)))
        rows = np.ascontiguousarray(np.stack([x, z, v.astype(float)], -1).reshape(n, -1))
        hs = [hashlib.blake2b(r_.tobytes(), digest_size=12).digest() for r_ in rows]
        C['traj_members'] += n
        C['traj_unique_call'] += len(set(hs))
        new = 0
        for h_ in hs:
            if h_ not in SEEN:
                SEEN[h_] = 1; new += 1
        C['traj_unique_global'] += new
    for e in fm(*args, **kw):
        C['fly_entries'] += 1
        C['fly_flights'] += len(e['L'])
        C['fly_members_total'] += len(e['who'])
        yield e
A.fly_members = fm2
hr, hf, ht = A._homing_ready, A._homing_forget, A._homing_touch
def hr2(dist, reqs):
    keys = hr(dist, reqs)
    C['ready_set'] += len(keys)
    C['ready_reqs'] += len(reqs)
    return keys
def hf2(keys):
    C['ready_unused'] += sum(1 for k in keys if k in A._HOMING_READY)
    C['ready_unused_members'] += sum(len(A._HOMING_READY[k][1]) for k in keys if k in A._HOMING_READY)
    return hf(keys)
def ht2(g, dist, move, starts):
    if move is not None and move.get('track'):
        k = (id(g), float(dist), A._move_key(move), np.asarray(starts, float).ravel().tobytes())
        C['touch_carried'] += 1
        C['touch_carried_ready' if k in A._HOMING_READY else 'touch_carried_miss'] += 1
        if k not in A._HOMING_READY:
            C['touch_carried_miss_starts'] += len(np.atleast_1d(starts))
    return ht(g, dist, move, starts)
A._homing_ready, A._homing_forget, A._homing_touch = hr2, hf2, ht2
STOP = {'stop': False}
def sampler():
    while not STOP['stop']:
        time.sleep(30)
        if STOP['stop']: return
        f = sys._current_frames().get(threading.main_thread().ident); st = []
        while f is not None:
            st.append(f'{f.f_code.co_name}:{f.f_lineno}'); f = f.f_back
        log(kind='tick', counts=dict(C), secs={k: round(v, 1) for k, v in S.items()}, stack=st[:30])
        if time.time() - T0 > a.cap_min * 60:
            log(kind='cap'); STOP['stop'] = True; _thread.interrupt_main(); return
threading.Thread(target=sampler, daemon=True).start()
cc = type('C', (), {})(); cc.__dict__.update(c.__dict__)
pairs = c.pairs[::a.every]; w = c.w[::a.every]
if a.dists:
    want_d = {round(float(x), 2) for x in a.dists.split(',')}
    sel = [i for i, p in enumerate(pairs) if round(float(p[0]), 2) in want_d]
    pairs = [pairs[i] for i in sel] if isinstance(pairs, list) else pairs[sel]
    w = w[sel]
cc.pairs, cc.w, cc.W = pairs, w, float(w.sum())
t1 = time.time()
ff = M.FollowupForm(cc, x)
log(kind='form', secs=round(time.time() - t1, 1), keys=len(ff.keys), dists=ff.dists, families=len(ff.model.families),
    open_bursts=len(ff.model.open_bursts), follow_bursts=len(ff.model.follow_bursts))
if a.tree:
    for g in ff.model.follow:
        if 'HOMING' not in g:
            continue
        spec = g['HOMING']
        t = A._HOMING_TABLES.get(spec['reg']) or A.AshTables(spec['reg'])
        for part in spec['parts']:
            print('part fire', part['fire'], 'aim', part['aim'], 'dmg', sorted(part['dmg']), 'launch', part['launch'] is not None)
            def walk(node, depth, how):
                r = t.bullet.get(node['bullet'])
                keys = ('numShoot', 'life', 'lifeRandomRange', 'shootAngleXMaxRandom', 'shootAngleYMaxRandom',
                        'intervalCreateTimeMin', 'intervalCreateTimeMax', 'intervalCreateWaitTime', 'FollowType',
                        'initVellocity', 'homingAngle', 'hitRadius', 'isInheritSpeedToChild', 'EmittePosType')
                print('  ' * depth, how, node['bullet'], None if r is None else {k: r.get(k) for k in keys},
                      'homes', None if r is None else A.homes(r), 'carrier', A.carrier(t, node))
                if depth > 12:
                    return
                for kind, ch in node['children'].items():
                    walk(ch, depth + 1, kind)
            walk(part['bt'], 0, 'root')
    sys.exit(0)
rel = ff.model.release
def release(dist):
    log(kind='dist_done', dist=dist, counts=dict(C), secs={k: round(v, 1) for k, v in S.items()},
        stages=len(ff.model._stages))
    return rel(dist)
ff.model.release = release
try:
    t1 = time.time()
    ps = ff.parts(x['value'], x['value_one'], x['geo'])
    net = np.array([p['net'] for p in ps])
    log(kind='done', secs=round(time.time() - t1, 1), net_mean=float(w @ net / w.sum()), net=net.tolist(), counts=dict(C))
    if a.look_test:
        # The same inputs read with a lookalike group of two (this key and its opening alone, alike
        # until the press): the form shared off `ff` (`with_look`) against one made afresh.
        other = a.look_other or a.key.split(':then-')[0]
        xo = None
        if other.startswith('name='):
            ojob = next(j for j in jobs if j['name'] == other[5:])
            for r in M.skill_job(c, ojob):
                if r.get('status') in ('scored', 'partial'):
                    other, xo = r['key'], M.profile_inputs(r)
                    break
        for r in (M.skill_job(c, job) if xo is None else ()):
            if r.get('key') == other:
                xo = M.profile_inputs(r)
        split = float(x['press']) if a.look_split is None else a.look_split
        grp = M.S.Lookalikes(A, {a.key: x['geo'], other: xo['geo']}, {(a.key, other): split})
        log(kind='look_group', other=other, split=split)
        lk = grp.member(a.key)
        t1, c1 = time.time(), time.process_time()
        fb = ff.with_look(lk)
        nb = np.array([p['net'] for p in fb.parts(x['value'], x['value_one'], x['geo'])])
        log(kind='shared', secs=round(time.time() - t1, 1), cpu_s=round(time.process_time() - c1, 1), net=nb.tolist())
        t1, c1 = time.time(), time.process_time()
        fc = M.FollowupForm(cc, x, look=lk)
        nc = np.array([p['net'] for p in fc.parts(x['value'], x['value_one'], x['geo'])])
        log(kind='fresh', secs=round(time.time() - t1, 1), cpu_s=round(time.process_time() - c1, 1), net=nc.tolist())
        log(kind='look_test', shared_equals_fresh=nb.tobytes() == nc.tobytes(),
            look_moves_net=nb.tobytes() != net.tobytes(), moved=int((nb != net).sum()), n=len(nb))
except KeyboardInterrupt:
    log(kind='interrupted', counts=dict(C), secs={k: round(v, 1) for k, v in S.items()})
STOP['stop'] = True
