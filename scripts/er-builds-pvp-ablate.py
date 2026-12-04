#!/usr/bin/env python3
"""`er-builds-pvp.py` with parts of the model switched off, for a before/after comparison.

    python3 scripts/er-builds-pvp-ablate.py --ablate kept-on,cast-buff -- --rl 150 --sweep F --json
    python3 scripts/er-builds-pvp-ablate.py --selftest

Every copy of a model module that loads (each `_sibling` loads its own) is patched as it loads,
through `SourceFileLoader.exec_module`:

* `kept-on`: `er-mechanics-buffs.Buffs.kept_on` returns `{}`, so no row is held on by a keeper
  (`held_by` and `lives` then see none either): the buff model before keepers were read.
* `cast-buff`: `er-mechanics-ashes.cast_buff` does nothing, so no skill hit carries the rows its
  own cast puts on mid-animation.

Everything after `--` goes to `er-builds-pvp.py` unchanged. Its `UNITS_STAMP_EXTRA` is set to the
ablation and this file's source stamp, so a `--units` DIR of the ablated model is never mixed with
the full model's.
"""
from __future__ import annotations

import argparse
import importlib._bootstrap_external as _be
import importlib.util
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

ABLATIONS = ("kept-on", "cast-buff")
#: {ablation: number of module copies patched}, filled as modules load.
PATCHED: dict = {}


def _patch(module, path: str, which: frozenset) -> None:
    name = Path(path).name
    if name == "er-mechanics-buffs.py" and "kept-on" in which and hasattr(module, "Buffs"):
        module.Buffs.kept_on = lambda self, ids: {}
        PATCHED["kept-on"] = PATCHED.get("kept-on", 0) + 1
    if name == "er-mechanics-ashes.py" and "cast-buff" in which and hasattr(module, "cast_buff"):
        module.cast_buff = lambda t, prof, ctx, hits: None
        PATCHED["cast-buff"] = PATCHED.get("cast-buff", 0) + 1


def install(which: frozenset) -> None:
    orig = _be.SourceFileLoader.exec_module

    def exec_module(self, module):
        orig(self, module)
        _patch(module, self.path, which)
    _be.SourceFileLoader.exec_module = exec_module


def load_pvp():
    spec = importlib.util.spec_from_file_location("er_builds_pvp", HERE / "er-builds-pvp.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def selftest() -> int:
    install(frozenset(ABLATIONS))
    pvp = load_pvp()
    ok = True
    buf = pvp._sibling("er-mechanics-buffs")
    ash = pvp._sibling("er-mechanics-ashes")
    checks = [(buf.Buffs.kept_on(None, [1841, 1849]) == {}, "kept_on returns {} on a copy loaded after install"),
              (ash.cast_buff(None, None, None, [{"x": 1}]) is None, "cast_buff does nothing"),
              (PATCHED.get("kept-on", 0) >= 1 and PATCHED.get("cast-buff", 0) >= 1,
               f"every copy that loads is patched {PATCHED}")]
    for cond, msg in checks:
        print(("ok   " if cond else "FAIL ") + msg)
        ok = ok and bool(cond)
    return 0 if ok else 1


def main() -> int:
    argv = sys.argv[1:]
    rest = []
    if "--" in argv:
        k = argv.index("--")
        argv, rest = argv[:k], argv[k + 1:]
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ablate", default="", help=f"comma-separated, of {', '.join(ABLATIONS)}")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args(argv)
    if a.selftest:
        return selftest()
    which = frozenset(x.strip() for x in a.ablate.split(",") if x.strip())
    if not which or which - set(ABLATIONS):
        ap.error(f"--ablate takes {', '.join(ABLATIONS)}")
    install(which)
    pvp = load_pvp()
    import er_source_stamp
    pvp.UNITS_STAMP_EXTRA = f"ablate={','.join(sorted(which))};{er_source_stamp.source_sha256(__file__)[:16]}"
    sys.argv = [str(HERE / "er-builds-pvp.py")] + rest
    try:
        return pvp.main()
    finally:
        print(f"# ablate {sorted(which)}: module copies patched {PATCHED}", file=sys.stderr)


if __name__ == "__main__":
    sys.exit(main())
