#!/usr/bin/env python3
"""Analyze a vanilla (telemetry-only, user-driven) reload FPS capture.

The reading is `gpu-oracle-delta.py --periods`; this name stays because
crates/er-telemetry-core/src/lib.rs names it as a reader of the flipper fields. It segments the
in-world periods on the play_time plateau of a System->Quit->Continue reload and reports the game
frame rate per period, so period 0 (boot-continue) can be compared to period 1 (the reload).

Usage: python3 scripts/analyze-vanilla-reload-fps.py <artifact-dir-or-jsonl>
"""
from __future__ import annotations

import importlib.util
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    spec = importlib.util.spec_from_file_location("gpu_oracle_delta", HERE / "gpu-oracle-delta.py")
    delta = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(delta)
    return delta.periods(sys.argv[1])


if __name__ == "__main__":
    raise SystemExit(main())
