"""How long the caster has been running back when a spaced whiff's punish window opens: per
`er-mechanics-spells.punish_situations` member, L = the opener's last live frame less his reaction
press (`er-mechanics-neutral.backoff_whiffs`), in 30 fps frames, weighted as the situations weigh
(scratch, dash). Prints the weighted distribution and the share with L >= 12 (0.4 s).
Usage: backrun.py > log (backrun.txt beside it is the 2026-11-21 run's output, made with the dash
worktree's scripts/; it now reads this checkout's scripts/, or ER_MECHANICS_SCRIPTS)"""
import importlib.util, json, os, sys
from pathlib import Path
SCRIPTS = Path(os.environ.get('ER_MECHANICS_SCRIPTS') or Path(__file__).resolve().parents[4] / 'scripts')
sys.path.insert(0, str(SCRIPTS))
spec = importlib.util.spec_from_file_location(
    'er_mechanics_spells', str(SCRIPTS / 'er-mechanics-spells.py'))
S = importlib.util.module_from_spec(spec); sys.modules[spec.name] = S; spec.loader.exec_module(S)

rl = 150
EX = S._mod('er_mechanics_exchange', 'er-mechanics-exchange.py')
NEU = S._mod('er_mechanics_neutral', 'er-mechanics-neutral.py')
AT = S._mod('er_mechanics_armor_targets', 'er-mechanics-armor-targets.py')
A = S._mod('er_mechanics_ashes', 'er-mechanics-ashes.py')
reg = S.ATK.Regulation(None)
raw = EX.opponent_pool(reg, EX.CACHE / 'builds.jsonl', rl - S.WINDOW, rl + S.WINDOW)
reach_mod = EX._reach_module()
ids = EX.weapon_ids()
count = {}
for key, _ in raw['builds']:
    count[key] = count.get(key, 0) + 1
hist = {}
tot = 0.0
for i, (key, n) in enumerate(sorted(count.items()), 1):
    if i % 50 == 0:
        print(f'  {i}/{len(count)}', file=sys.stderr, flush=True)
    name, grip = key.rsplit('|', 1)
    two = grip == '2h'
    g = 'both' if two else 'one'
    off = S.ATK.TWO_HAND_JUDGE_OFFSET if two else 0
    rows = S.ATK.weapon_attacks(reg, ids[name], g)
    summary = reach_mod.reach_summary(ids[name], g)
    fams = []
    for judges in AT.FAMILY_JUDGES.values():
        got = [r for r in rows if r.get('judge') in {j + off for j in judges} and r.get('hit_windows')
               and r['cancel_frame'].get('dodge') is not None and r['cancel_frame'].get('move') is not None]
        if got:
            fams.append(got)
    for got in fams:
        for atk in got:
            share = n / len(fams) / len(got)
            reach = (summary.get(atk['slot']) or {}).get('world_reach_m')
            if reach is None:
                reach = reach_mod.class_fallback(ids[name], g, atk['slot']).get('world_reach_m')
            if reach is None:
                continue
            start = min(w[0] for w in atk['hit_windows'])
            end = max(w[1] for w in atk['hit_windows'])
            for delay, w in A.reaction_delays():
                press = delay
                if not press < start:
                    continue
                L = max(0.0, end - press)
                k = round(L * 2) / 2
                hist[k] = hist.get(k, 0.0) + share * w
                tot += share * w
cum = 0.0
for k in sorted(hist):
    cum += hist[k]
    print(f'L {k:5.1f} frames  share {hist[k] / tot:.4f}  cum {cum / tot:.4f}')
ge = sum(v for k, v in hist.items() if k >= 12.0) / tot
mean_wait = sum(v * max(0.0, 12.0 - k) for k, v in hist.items()) / tot
print('JSON ' + json.dumps({'share_L_ge_12': ge, 'mean_wait_frames': mean_wait}))
