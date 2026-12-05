"""One attack-similarity set through the run's own path (`run --only NAME --jobs 1`), as
gl-stall/scripts/gl-run.py runs it, with `_AimTable.aim` counted (and, with --check, the reference
aim of --ref-ashes run beside the module's on every call and compared bit for bit).

    python3 ffut-run.py --scripts DIR --name 'Flame Fall Upon Them' --key spell:6020:tap --trail file
        [--cap-min M] [--check REF_ASHES]

Prints JSON lines: launch, skip, start, tick (every 60 s, with aim counters), end (each item's
hashes), or interrupted at the cap.
"""
import argparse, ast, collections, importlib.util, json, os, sys, threading, time, _thread
ap = argparse.ArgumentParser()
ap.add_argument('--scripts', required=True)
ap.add_argument('--name', action='append', help="an --only name (repeat for more); default 'Flame Fall Upon Them'")
ap.add_argument('--key', default='spell:6020:tap')
ap.add_argument('--cap-min', type=float, default=120)
ap.add_argument('--trail', required=True)
ap.add_argument('--check', default='', help='ashes file whose _AimTable.aim is the reference')
ap.add_argument('--light', action='store_true', help='count plans and chains only (timing runs)')
ap.add_argument('--dump', default='', help='pickle sample tables and their calls here at the end/cap')
a = ap.parse_args()
sys.path.insert(0, a.scripts)
spec = importlib.util.spec_from_file_location('er_mechanics_attack_similarity', a.scripts + '/er-mechanics-attack-similarity.py')
m = importlib.util.module_from_spec(spec); sys.modules[spec.name] = m; spec.loader.exec_module(m)
T0 = time.time()


def emit(**r):
    r['t'] = round(time.time() - T0, 1); r['cpu'] = round(time.process_time(), 1)
    print(json.dumps(r, default=str), flush=True)


WANT = set(a.key.split(','))
orig = m._profile_batch
STATE = {'stop': False}
C = collections.Counter()
SEC = collections.defaultdict(float)
TAB = {}       # id(table) -> per-table stats
TABS = []      # sample tables kept alive for --dump
MINT = {}      # (id(table), floor) -> least t asked
SEEN_TAB = set()  # digests of every table's content made
SEEN_HE = set()   # hashes of `_homing_entries` keys flown


def wrap_aim(A):
    import numpy as np
    AT = A._AimTable
    new = AT.aim
    ref = None
    if a.check:
        src = open(a.check, encoding='utf-8').read()
        tree = ast.parse(src)
        for node in tree.body:
            if isinstance(node, ast.ClassDef) and node.name == '_AimTable':
                for f in node.body:
                    if isinstance(f, ast.FunctionDef) and f.name == 'aim':
                        mod = ast.Module(body=[f], type_ignores=[])
                        ns = {}
                        exec(compile(mod, a.check, 'exec'), A.__dict__, ns)
                        ref = ns['aim']
        assert ref is not None, 'no reference aim'
    init0 = AT.__init__

    def init(self, *ar, **kw):
        t = time.perf_counter()
        init0(self, *ar, **kw)
        SEC['init'] += time.perf_counter() - t
        C['tables'] += 1
        import hashlib
        hh = hashlib.blake2b(self.mat.tobytes() + repr((self.mat.shape, self.w, self.step,
                             [None if g is None else getattr(g, 'sig', id(g)) for g in self.gains],
                             [None if v is None else v.tobytes() for v in self.vals])).encode(), digest_size=12).digest()
        if hh in SEEN_TAB:
            C['tables_again'] += 1
        SEEN_TAB.add(hh)
        TAB[id(self)] = {'calls': 0, 'floors': set(), 'edges': len(self.edges), 'members': len(self.w)}
        if a.dump and len(TABS) < 400:
            TABS.append((self, []))
            self._ffut_calls = TABS[-1][1]

    def aim(self, t, floor=None):
        st = TAB.get(id(self))
        e = self.errors
        nA = int(((self.edges[self.edges + A.EDGE_EPS > t + e[0]][:, None] - e[None, :] + A.EDGE_EPS) > t).sum())
        k = (id(self), floor)
        prev = MINT.get(k)
        if prev is not None and prev <= t:
            C['calls_covered'] += 1
            C['aims_covered'] += nA
        else:
            C['calls_fresh'] += 1
            C['aims_fresh'] += nA
            MINT[k] = t if prev is None else min(prev, t)
        if st is not None:
            st['calls'] += 1
            st['floors'].add(floor)
        C['calls'] += 1
        C['aims'] += nA + 1
        pos = self._gain_rows()[0]
        C['aim_rows'] += (nA + 1) * len(pos)
        tt = time.perf_counter()
        got = new(self, t, floor)
        SEC['aim'] += time.perf_counter() - tt
        if ref is not None:
            tt = time.perf_counter()
            want = ref(self, t, floor)
            SEC['aim_ref'] += time.perf_counter() - tt
            C['checked'] += 1
            if not (got == want or (got is not None and want is not None and np.float64(got).tobytes() == np.float64(want).tobytes())):
                C['mismatch'] += 1
                if C['mismatch'] <= 5:
                    emit(kind='mismatch', t=t, floor=floor, got=got, want=want)
        calls = getattr(self, '_ffut_calls', None)
        if calls is not None and len(calls) < 2000:
            calls.append((t, floor, got))
        return got
    AT.__init__, AT.aim = init, aim
    if hasattr(AT, '_aims'):
        aims0 = AT._aims

        def held(self):
            return sum(w[1].nbytes for w in (self.worths or {}).values()) + (
                0 if self.cands is None else self.cands[0].nbytes + self.cands[1].nbytes)

        def _aims(self, ts, floor=None):
            tt = time.perf_counter()
            b0 = held(self)
            got = aims0(self, ts, floor)
            C['worth_bytes'] += held(self) - b0
            C['worth_bytes_cycle_max'] = max(C['worth_bytes_cycle_max'], C['worth_bytes'] - C['worth_bytes_at_forget'])
            SEC['_aims'] += time.perf_counter() - tt
            C['_aims_calls'] += 1
            C['_aims_ts'] += len(ts)
            if ref is not None:
                tt = time.perf_counter()
                for t, x in zip(ts, got):
                    want = ref(self, t, floor)
                    C['checked'] += 1
                    if not (x == want or (x is not None and want is not None
                                          and np.float64(x).tobytes() == np.float64(want).tobytes())):
                        C['mismatch'] += 1
                        if C['mismatch'] <= 5:
                            emit(kind='mismatch', t=t, floor=floor, got=x, want=want)
                SEC['aim_ref'] += time.perf_counter() - tt
            return got
        AT._aims = _aims
    flm = A.forget_look_memos

    def forget():
        C['look_forgets'] += 1
        C['worth_bytes_at_forget'] = C['worth_bytes']
        flm()
    A.forget_look_memos = forget
    fr = A.forget_reads

    def forget_reads():
        C['forget_reads'] += 1
        fr()
    A.forget_reads = forget_reads
    he = A._homing_entries

    def homing_entries(part, reg, dist, moves, air, starts, keep=True, least=False):
        tt = time.perf_counter()
        hit = None
        if keep and not isinstance(starts, (list, tuple)):
            sig = A._part_sig({**part, 'index': None, 'rows': None})
            keys = [(sig, round(float(dist), 4), A._move_key(mv), air, starts.tobytes()) for mv in moves]
            hit = all(k in A._HOMING_TOUCH for k in keys)
            hk = hash(tuple(keys))
            if not hit:
                C['he_again' if hk in SEEN_HE else 'he_new'] += 1
                SEEN_HE.add(hk)
            else:
                C['he_hit'] += 1
        else:
            C['he_nokeep'] += 1
        n0 = len(A._HOMING_TOUCH)
        try:
            return he(part, reg, dist, moves, air, starts, keep, least)
        finally:
            if len(A._HOMING_TOUCH) < n0:
                C['homing_clears'] += 1
            SEC['he_hit' if hit else 'he_miss' if hit is False else 'he_nokeep'] += time.perf_counter() - tt
    A._homing_entries = homing_entries
    lp = A.lookalike_plan

    def lookalike_plan(*ar, **kw):
        tt = time.perf_counter()
        C['lookalike_plans'] += 1
        try:
            return lp(*ar, **kw)
        finally:
            SEC['lookalike_plan'] += time.perf_counter() - tt
    A.lookalike_plan = lookalike_plan


def counters():
    by = collections.Counter()
    tabs = list(TAB.values())
    A_ = sys.modules.get('er_mechanics_ashes')
    if A_ is not None and hasattr(A_, '_AIM_WORTHS'):
        C['aim_worths_entries'] = len(A_._AIM_WORTHS)
        C['aim_worths_held'] = A_._AIM_WORTHS_HELD[0]
    try:
        for ln in open('/proc/self/status'):
            if ln.startswith(('VmRSS:', 'VmHWM:')):
                C[ln.split(':')[0]] = int(ln.split()[1]) * 1024
    except OSError:
        pass
    for st in tabs:
        c = st['calls']
        by['<=1' if c <= 1 else '2-9' if c < 10 else '10-99' if c < 100 else '100-999' if c < 1000 else '1000+'] += 1
    nf = collections.Counter(min(len(st['floors']), 10) for st in tabs)
    top = sorted(tabs, key=lambda s: -s['calls'])[:5]
    return dict(C=dict(C), sec={k: round(v, 1) for k, v in SEC.items()}, calls_per_table=dict(by),
                floors_per_table=dict(nf), top=[{k: (len(v) if isinstance(v, set) else v) for k, v in s.items()} for s in top])


def dump():
    if not a.dump:
        return
    import pickle
    keep = []
    for tab, calls in TABS:
        d = {k: v for k, v in tab.__dict__.items() if k not in ('kept', '_ffut_calls')}
        d['fast'] = None
        d['plain'] = None
        try:
            pickle.dumps(d)
        except Exception as e:  # noqa: BLE001
            C['dump_skip'] += 1
            continue
        keep.append((d, list(calls)))
    with open(a.dump, 'wb') as f:
        pickle.dump(keep, f)
    emit(kind='dumped', tables=len(keep))


def sampler(t0):
    while not STATE['stop']:
        time.sleep(60)
        if STATE['stop']:
            return
        f = sys._current_frames().get(threading.main_thread().ident)
        st = []
        while f is not None:
            st.append(f'{f.f_code.co_name}:{f.f_lineno}')
            f = f.f_back
        try:
            emit(kind='tick', mins=round((time.time() - t0) / 60, 1), stack=st[:8], **counters())
        except Exception as e:  # noqa: BLE001  (the cap below must still fire)
            emit(kind='tick_error', error=repr(e))
        if time.time() - t0 > a.cap_min * 60:
            emit(kind='cap')
            _thread.interrupt_main()
            return


def one(keys):
    if not WANT & set(keys):
        emit(kind='skip', keys=list(keys))
        return []
    emit(kind='start', keys=list(keys))
    A = m._SIM['ctx'].A
    if not getattr(A._AimTable, '_ffut', False):
        if a.light:
            # Progress only: the plans and chains read, which both codes read alike.
            for nm in ('lookalike_plan', 'dodge_chain'):
                f0 = getattr(A, nm)

                def w(*ar, _f=f0, _n=nm, **kw):
                    C[_n] += 1
                    return _f(*ar, **kw)
                setattr(A, nm, w)
        else:
            wrap_aim(A)
        A._AimTable._ffut = True
    t0, c0 = time.time(), time.process_time()
    threading.Thread(target=sampler, args=(t0,), daemon=True).start()
    try:
        got = orig(keys)
    except KeyboardInterrupt:
        emit(kind='interrupted', secs=round(time.time() - t0, 1), cpu_s=round(time.process_time() - c0, 1), **counters())
        dump()
        os._exit(0)
    STATE['stop'] = True
    import hashlib
    import numpy as np

    def h(v):
        try:
            return hashlib.blake2b(np.ascontiguousarray(np.asarray(v, float)).tobytes(), digest_size=10).hexdigest()
        except (TypeError, ValueError):
            return repr(v)[:80]
    items = []
    for x in got:
        k, arr, nets = x[0], x[1], x[2]
        it = {'key': k, 'wall': round(x[4], 1), 'cpu': round(x[5], 1),
              'mem': {q: x[6].get(q) for q in ('rss', 'hwm', 'rss_after')} if isinstance(x[6], dict) else None}
        try:
            it['basis'] = None if not arr else {n_: h(v) for n_, v in sorted(arr.items()) if n_ != 'aims_won'}
            it['basis_net_mean'] = None if not arr else float(np.asarray(arr['net'], float).mean())
            it['lines'] = {str(w): ([h(q) for q in v] if isinstance(v, (list, tuple)) else h(v))
                           for w, v in sorted((nets or {}).items(), key=lambda e: str(e[0]))}
            it['errs'] = repr(x[3])[:200]
        except Exception as e:  # noqa: BLE001
            it['summary_error'] = repr(e)
        items.append(it)
    emit(kind='end', secs=round(time.time() - t0, 1), cpu_s=round(time.process_time() - c0, 1), items=items, **counters())
    dump()
    WANT.difference_update(keys)
    if not WANT:
        os._exit(0)
    return got


m._profile_batch = one
argv = ['--jobs', '1', '--no-heatmaps']
for n_ in a.name or ['Flame Fall Upon Them']:
    argv += ['--only', n_]
ap2, aa = m.build_args(argv)
tm = m.Timing(out=sys.stderr, trail=a.trail)
emit(kind='launch', argv=argv, pid=os.getpid(), key=a.key, scripts=a.scripts)
m.run(aa, log=lambda *x, **k: print(*x, file=sys.stderr, flush=True), timing=tm)
emit(kind='no target set ran')
