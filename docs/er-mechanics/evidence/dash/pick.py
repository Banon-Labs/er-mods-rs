"""Carian Slicer's dash (STR 15 / DEX 11 / INT 80) per candidate situation with no wait and with the
whole hold, to choose a selftest situation where the two differ (scratch, dash). pick.txt beside it
is the 2026-11-21 run's output, made with the dash worktree's scripts/; it now reads this checkout's
scripts/, or ER_MECHANICS_SCRIPTS."""
import importlib.util, os, sys
from pathlib import Path
SCRIPTS = Path(os.environ.get('ER_MECHANICS_SCRIPTS') or Path(__file__).resolve().parents[4] / 'scripts')
sys.path.insert(0, str(SCRIPTS))
spec = importlib.util.spec_from_file_location(
    'er_mechanics_spells', str(SCRIPTS / 'er-mechanics-spells.py'))
S = importlib.util.module_from_spec(spec); sys.modules[spec.name] = S; spec.loader.exec_module(S)
m = S.SpellModel()
staff = m.catalyst('Glintstone Staff+25')
slicer = m.by_name['carian slicer']
st, dfn = {'int': 80, 'dex': 11}, m.defender(150)
cs = [c for c in m.cast_inputs(slicer, staff, st, defender=dfn) if c['variant'] == 'dash']
for sit in [(4.0, 14.0, 14.0), (3.0, 10.0, 10.0), (5.0, 20.0, 20.0), (6.0, 25.0, 25.0), (3.5, 6.0, 6.0),
            (4.0, 8.0, 8.0), (2.6, 18.0, 23.0), (7.0, 30.0, 30.0)]:
    a = m.punish_values(slicer, staff, st, [sit], defender=dfn, strikes=[15.0], casts=cs, sprint=[sit])[0]
    b = m.punish_values(slicer, staff, st, [sit], defender=dfn, strikes=[15.0], casts=cs)[0]
    print(sit, 'no wait', round(a[0], 2), 'whole hold', round(b[0], 2), 'at', S.sprint_situations([sit]), flush=True)
