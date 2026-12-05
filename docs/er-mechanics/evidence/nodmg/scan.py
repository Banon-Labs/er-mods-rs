"""Every player spell (named Magic row) whose fired refs carry no damaging hit by the spell rule
(`SpellModel.ref_hits` empty on every fired ref): does damage sit behind a SpEffect behaviorId
(BehaviorParam_PC -> Bullet/AtkParam), and does any fired node carry hostile status build-up?
Run: python3 docs/er-mechanics/evidence/nodmg/scan.py. scan.out beside it is the 2026-11-22 run's
output, made with the nodmg worktree's scripts/; it now reads this checkout's scripts/, or
ER_MECHANICS_SCRIPTS."""
import importlib.util, os, sys
from pathlib import Path
SCRIPTS = Path(os.environ.get('ER_MECHANICS_SCRIPTS') or Path(__file__).resolve().parents[4] / 'scripts')
sys.path.insert(0, str(SCRIPTS))
spec = importlib.util.spec_from_file_location(
    'er_mechanics_spells', str(SCRIPTS / 'er-mechanics-spells.py'))
S = importlib.util.module_from_spec(spec)
sys.modules['er_mechanics_spells'] = S
spec.loader.exec_module(S)
SM = S.SpellModel()
files = SM.cast.t._files


def full(stem):
    return {r['id']: r for r in S.PR.rows(S.PR.param_bytes(files, stem), None)[0]}


BEH = full('BehaviorParam_PC')
BUL = full('Bullet')
ATK = full('AtkParam_Pc')
SPE = full('SpEffectParam')
STATUS = ('poizonAttackPower', 'diseaseAttackPower', 'bloodAttackPower', 'curseAttackPower', 'freezeAttackPower',
          'sleepAttackPower', 'madnessAttackPower')


def damaging_tree(b, seen):
    if b <= 0 or b in seen or b not in BUL:
        return []
    seen.add(b)
    r = BUL[b]
    out = [(b, r['atkId_Bullet'])] if SM._damaging(r['atkId_Bullet']) else []
    for c in (r['HitBulletID'], r['intervalCreateBulletId']):
        out += damaging_tree(c, seen)
    return out


def behind(sid, depth=0):
    """Damaging (bullet, atk) reached from SpEffect `sid` through behaviorId / cycle / replace."""
    r = SPE.get(sid)
    if r is None or depth > 6:
        return []
    out = []
    beh = BEH.get(r.get('behaviorId', -1))
    if beh and beh['refId'] > 0:
        if beh['refType'] == 1:
            out += [('beh', r['behaviorId'], x) for x in damaging_tree(beh['refId'], set())]
        elif beh['refType'] == 0 and SM._damaging(beh['refId']):
            out.append(('beh', r['behaviorId'], (None, beh['refId'])))
    for k in ('cycleOccurrenceSpEffectId', 'replaceSpEffectId'):
        v = r.get(k, -1)
        if isinstance(v, int) and v > 0 and v != sid:
            out += behind(v, depth + 1)
    return out


for mid, nm in sorted(SM.names.items()):
    m = SM.magic[mid]
    try:
        refs = sorted({n for _, anim in SM.variants(mid) for _, n in SM.release_events(mid, anim)[1]})
    except Exception as e:  # noqa: BLE001 - a scan; report and go on
        print(mid, nm, 'ERR', repr(e))
        continue
    if not refs or any(SM.ref_hits(mid, n) for n in refs):
        continue
    sps, status = [], set()
    for n in refs:
        k, rid = m[f'refCategory{n}'], m[f'refId{n}']
        if rid <= 0:
            continue
        if k == 2:
            sps.append((None, rid))
        elif k == 1:
            for b in SM._tree_rows(rid):
                r = BUL[b]
                sps += [(b, r[f'spEffectId{i}']) for i in range(5) if r[f'spEffectId{i}'] > 0]
                a = ATK.get(r['atkId_Bullet']) or {}
                sps += [(b, a.get(f'spEffectId{i}', -1)) for i in range(5) if a.get(f'spEffectId{i}', -1) > 0]
    for b, s in sps:
        row = SPE.get(s) or {}
        status |= {f for f in STATUS if row.get(f, 0) > 0}
    beh = [(b, s, x) for b, s in sps for x in behind(s)]
    if beh or status:
        print(mid, nm, 'obtainable' if SM.obtainable(mid) else 'NOT obtainable', 'status', sorted(status),
              'behind', beh[:4])
