"""Carian Slicer's sprint cast (045040) coverage for the Intelligence line (STR 15 / DEX 11 / INT 80)
three ways, as the carian worktree's sens.py reads it (net_parts over the punish situations):
'as sprinting' at the whiff's own situations (the old premise), 'verified' at
`sprint_situations` of the situations (the hold left after the run back), and 'whole hold' with
no run back held (every situation waits 12 frames). Also the mean wait and the share that waits
nothing (scratch, dash). Usage: sens_dash.py > log (sens_dash.txt beside it is the 2026-11-21 run's
output, made with the dash worktree's scripts/; it now reads this checkout's scripts/, or
ER_MECHANICS_SCRIPTS)"""
import importlib.util, json, os, sys
from pathlib import Path
import numpy as np
SCRIPTS = Path(os.environ.get('ER_MECHANICS_SCRIPTS') or Path(__file__).resolve().parents[4] / 'scripts')
sys.path.insert(0, str(SCRIPTS))
spec = importlib.util.spec_from_file_location(
    'er_mechanics_attack_similarity',
    str(SCRIPTS / 'er-mechanics-attack-similarity.py'))
m = importlib.util.module_from_spec(spec); sys.modules[spec.name] = m; spec.loader.exec_module(m)
S = m.S
stats = {'str': 15, 'dex': 11, 'int': 80, 'fth': 8, 'arc': 9}
c = m.Context(stats, m.DEFAULT_CATALYSTS, 150, False, builds=[])
SM, A = c.SM, c.A
mid = SM.by_name['carian slicer']
cat = next(cc for cc in c.cats if SM.can_cast(mid, cc))
v = next(x for x in SM.evaluate(mid, cat, c.stats, (), None, c.dfn, False, True) if x['variant'] == 'dash')
sc = m.spell_scoring(c, mid, cat, v)
w, W = c.w, c.W
waits = np.array([s['sprint_wait'] for s in c.situations], float)
print(f'mean wait {float(w @ waits / W):.3f} frames, share waiting nothing {float(w @ (waits == 0) / W):.4f}', flush=True)
out = {'mean_wait': float(w @ waits / W), 'share_no_wait': float(w @ (waits == 0) / W)}
whole = S.sprint_situations([(d, f, r) for d, f, r in c.pairs])
for label, pairs in (('as sprinting', c.pairs), ('verified', c.sprint_pairs), ('whole hold', whole)):
    parts = S.net_parts(A, sc['geo'], sc['value'], pairs, v['roll'], c.strikes, value_one=sc['value_one'], defender=c.dfn)
    net = np.array([p['net'] for p in parts])
    out[label] = float(w @ np.maximum(net, 0) / W)
    gaps = [p['gap'] for p in parts]
    runin = float(w @ np.array([g is not None for g in gaps], float) / W)
    print(f'{label}: cov {out[label]:.2f} HP a whiff, run-in taken in {runin:.3f} of the weight', flush=True)
print('JSON ' + json.dumps(out))
