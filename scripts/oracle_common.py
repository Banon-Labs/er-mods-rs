"""Shared logic for the real-oracle tools, user 2026-07-20: the telemetry-timeseries readers
(`read_jsonl`, `resolve_timeseries`, `load_rows`) of gpu-oracle-delta.py and
oracle-steadystate-diff.py.

A telemetry timeseries is a list of per-poll dicts ({"t_ms", ...oracle_* fields...}).
"""
from __future__ import annotations

import json
import os
from pathlib import Path


def read_jsonl(path) -> list[dict]:
    """Every JSON line of a telemetry timeseries, in file order; blank and unparsable lines are
    skipped (a line the DLL was writing when the run was stopped)."""
    rows = []
    for line in Path(path).read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return rows


def resolve_timeseries(path: str, names: tuple[str, ...]) -> str:
    """`path` itself, or when it is a run's artifact directory, the first of `names` in it that
    exists (`path` unchanged when none does). Spelled as given, since the readers print it."""
    if os.path.isdir(path):
        for name in names:
            candidate = os.path.join(path, name)
            if os.path.exists(candidate):
                return candidate
    return path


def load_rows(path: Path) -> list[dict]:
    return sorted(read_jsonl(path), key=lambda r: r.get("t_ms", 0))


def selftest() -> int:
    import tempfile

    failed = []

    def check(name: str, ok: bool) -> None:
        print(f"  {'ok  ' if ok else 'FAIL'} {name}")
        if not ok:
            failed.append(name)

    with tempfile.TemporaryDirectory() as tmp:
        run = Path(tmp) / "run"
        run.mkdir()
        series = run / "second.jsonl"
        series.write_text('{"t_ms": 20}\n\n  {"t_ms": 10}  \nnot json\n{"t_ms": 30', encoding="utf-8")
        check("read_jsonl keeps file order and skips blank and broken lines",
              read_jsonl(series) == [{"t_ms": 20}, {"t_ms": 10}])
        check("load_rows sorts by t_ms", load_rows(series) == [{"t_ms": 10}, {"t_ms": 20}])
        check("a directory resolves to the first named file in it",
              resolve_timeseries(str(run), ("first.jsonl", "second.jsonl")) == os.path.join(str(run), "second.jsonl"))
        check("a directory with none of them is returned as given",
              resolve_timeseries(str(run), ("first.jsonl",)) == str(run))
        check("a file is returned as typed", resolve_timeseries(str(series), ("x",)) == str(series))
    print(f"oracle_common selftest: {'FAIL ' + ', '.join(failed) if failed else 'ok'}")
    return 1 if failed else 0


if __name__ == "__main__":
    import sys

    sys.exit(selftest() if sys.argv[1:] == ["--selftest"] else 2)
