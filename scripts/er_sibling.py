#!/usr/bin/env python3
"""Load a sibling script from this directory by file name, once per process.

Most scripts here are named with hyphens (`regulation-params.py`), which `import` cannot spell,
so about two hundred of them carried their own `spec_from_file_location` loader under fifteen
names. Those copies disagree on two things that matter:

  * Caching. Some register the module in `sys.modules`, most do not, so one process could hold
    two instances of the same file and two copies of any module-level cache.
  * The key. The same file was registered as `regulation_params`, `_ersc_disas`, a caller's
    own `name` argument, or nothing. Two instances under two keys are two different modules:
    `isinstance` across them fails, and a dataclass defined in one is not the other's.

`load` is the one loader: the key is the file stem with `-` -> `_` unless the caller passes
`name`, and a second `load` of the same file returns the first module. The module is placed in
`sys.modules` before it runs, which `dataclasses` and `typing.get_type_hints` need.

A caller that deliberately wants a separate instance (a script that loads a second copy to
compare against, such as gen-r3-weapon-boards' `er_mechanics_weapon_card_gen`) passes its own
`name`, or `fresh=True` for an unregistered instance.

    import er_sibling
    RP = er_sibling.load("regulation-params.py")          # sys.modules["regulation_params"]

    python3 scripts/er_sibling.py --selftest
"""

from __future__ import annotations

import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def module_key(fname: str) -> str:
    """The `sys.modules` key `load` uses for a file: its stem with `-` turned into `_`."""
    return os.path.splitext(os.path.basename(fname))[0].replace("-", "_")


def load(fname: str, name: str | None = None, fresh: bool = False):
    """The module for `fname` (a file name in this directory, or a path), loaded at most once.

    Raises ImportError when the key is already taken by a module from a different file, rather
    than handing back the wrong module or silently replacing it.
    """
    path = fname if os.path.isabs(fname) else os.path.join(HERE, fname)
    key = name or module_key(fname)
    real = os.path.realpath(path)
    if not fresh:
        existing = sys.modules.get(key)
        if existing is not None:
            loaded_from = getattr(existing, "__file__", None)
            if loaded_from and os.path.realpath(loaded_from) == real:
                return existing
            raise ImportError(f"er_sibling: sys.modules[{key!r}] is {loaded_from!r}, not {path}")
    spec = importlib.util.spec_from_file_location(key, path)
    if spec is None or spec.loader is None:
        raise ImportError(f"er_sibling: cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    if fresh:
        spec.loader.exec_module(module)
        return module
    sys.modules[key] = module
    try:
        spec.loader.exec_module(module)
    except BaseException:
        sys.modules.pop(key, None)
        raise
    return module


def selftest() -> int:
    import tempfile

    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        body = ("import dataclasses\nLOADS = globals().get('LOADS', 0) + 1\n"
                "@dataclasses.dataclass\nclass Row:\n    x: int = 1\n")
        first = os.path.join(tmp, "er-sibling-probe-a.py")
        other = os.path.join(tmp, "er_sibling_probe_a.py")
        broken = os.path.join(tmp, "er-sibling-probe-broken.py")
        for path, text in ((first, body), (other, body), (broken, "raise RuntimeError('x')\n")):
            with open(path, "w", encoding="utf-8") as handle:
                handle.write(text)
        try:
            one = load(first)
            two = load(first)
            if one is not two:
                failures.append("a second load returned a new module")
            if module_key(first) != "er_sibling_probe_a" or sys.modules.get("er_sibling_probe_a") is not one:
                failures.append("key is not the stem with - -> _")
            if one.Row().x != 1:
                failures.append("dataclass in a loaded module did not work")
            if load(first, fresh=True) is one:
                failures.append("fresh=True returned the cached module")
            if load(first, name="er_sibling_probe_copy") is one:
                failures.append("an explicit name returned the default-key module")
            try:
                load(other)
            except ImportError:
                pass
            else:
                failures.append("a key collision with a different file was not refused")
            try:
                load(broken)
            except RuntimeError:
                if "er_sibling_probe_broken" in sys.modules:
                    failures.append("a module that failed to run stayed in sys.modules")
            else:
                failures.append("a failing module did not raise")
        finally:
            for key in ("er_sibling_probe_a", "er_sibling_probe_copy", "er_sibling_probe_broken"):
                sys.modules.pop(key, None)
    for line in failures:
        print("FAIL", line)
    print(f"er_sibling selftest: {'FAILED' if failures else 'ok'} ({len(failures)} failure(s))")
    return 1 if failures else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    print(__doc__.strip().splitlines()[0])
    print("usage: python3 scripts/er_sibling.py --selftest")
    sys.exit(2)
