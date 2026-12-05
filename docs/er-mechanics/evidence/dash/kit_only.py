"""One `--only` run (`--jobs 1`) of the named spells, skill namesakes left out, with per line and key
the coverage (w @ max(net, 0) / W) and a hash of the net array, so two checkouts' runs can be
compared key by key (scratch, dash; the carian worktree's kit_only.py with a dash checkout).
Usage: kit_only.py SCRIPTS_DIR name...
only_r21.txt and only_dash.txt beside it are its 2026-11-21 runs with the r21 worktree's scripts/
(before the dash change) and the dash worktree's (after); both checkouts are gone, so the first
argument is now the scripts/ directory of the checkout to read."""
import hashlib, importlib.util, json, sys
from pathlib import Path
import numpy as np
SCRIPTS, names = Path(sys.argv[1]), sys.argv[2:]
sys.path.insert(0, str(SCRIPTS))
spec = importlib.util.spec_from_file_location(
    'er_mechanics_attack_similarity', str(SCRIPTS / 'er-mechanics-attack-similarity.py'))
m = importlib.util.module_from_spec(spec)
sys.modules['er_mechanics_attack_similarity'] = m
spec.loader.exec_module(m)
_skill_candidates = m.skill_candidates


def _no_namesake(c):
    jobs, out = _skill_candidates(c)
    return [j for j in jobs if j['name'] not in names], out


m.skill_candidates = _no_namesake
argv = ['--jobs', '1', '--no-heatmaps']
for n in names:
    argv += ['--only', n]
ap, a = m.build_args(argv)
tm = m.Timing(out=sys.stderr, trail=m.trail_path())
res, an = m.run(a, log=lambda *x, **k: print(*x, flush=True), timing=tm)
w = np.asarray(res.w, float)
W = w.sum()


def cov(v):
    return float(w @ np.maximum(v, 0) / W)


out = {}
for b in res.builds:
    rows = {}
    for k, (net, one) in sorted(b['nets'].items()):
        if net is None:
            rows[k] = None
            continue
        arr = np.asarray(net, float)
        rows[k] = {'cov': round(cov(arr), 6), 'hash': hashlib.sha256(arr.tobytes()).hexdigest()[:16]}
    out[b['name']] = {'stats': b['stats'], 'keys': rows}
print('KIT JSON')
print(json.dumps(out, indent=1))
