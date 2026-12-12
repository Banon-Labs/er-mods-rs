#!/usr/bin/env python3
"""Run the AI lab's host Lua tests, `scripts/frida/ai-lua/tests/*.lua`, under lua5.1.

Each test loads `_lab.lua` (and a brain from `mods/`) the way the game does, over stand-in `ai`
objects, and fails by an uncaught `assert`, which makes lua5.1 exit non-zero. Before this gate
nothing ran them: their headers said to run them by hand, and nothing did.

Where lua5.1 is not installed (a CI runner) the gate prints that it checked nothing and exits 0;
the ledger row in docs/ci-gate-portability.tsv marks it `blocked` on lua5.1, so check.sh reports
it as skipped there, never as passed.

    python3 scripts/test-ai-lua-host.py             # the gate
    python3 scripts/test-ai-lua-host.py --selftest  # proves a failing assert goes red
"""

from __future__ import annotations

import shutil
import sys
import tempfile
from pathlib import Path

import starved_or_hung  # sits beside this script in scripts/

TESTS_DIR = Path(__file__).resolve().parent / "frida" / "ai-lua" / "tests"
TEST_TIMEOUT_SECONDS = 20


def run_tests(lua: str, tests: list[Path]) -> list[str]:
    """Run each test file under `lua`; return one failure line per test that did not exit 0."""
    failures = []
    for test in tests:
        try:
            # One window of scripts/starved_or_hung.py: a test starved under the suite's SCHED_IDLE
            # gets more; a hung or spinning one raises NoAnswer.
            run = starved_or_hung.run([lua, str(test)], text=True, window=TEST_TIMEOUT_SECONDS)
        except starved_or_hung.NoAnswer as exc:
            failures.append(f"{test.name}: no answer ({exc})")
            continue
        if run.returncode != 0:
            # The first stderr line is lua's error message; the rest is its traceback.
            detail = (run.stderr or run.stdout).strip().splitlines()
            failures.append(f"{test.name}: rc={run.returncode} {detail[0] if detail else ''}")
        else:
            print(f"PASS {test.name}: {run.stdout.strip()}")
    return failures


def selftest(lua: str) -> int:
    with tempfile.TemporaryDirectory() as work:
        good = Path(work) / "good.lua"
        bad = Path(work) / "bad.lua"
        good.write_text('assert(1 == 1)\nprint("ok")\n', encoding="utf-8")
        bad.write_text('assert(1 == 2, "planted failure")\n', encoding="utf-8")
        checks = {
            "a passing test reports no failure": run_tests(lua, [good]) == [],
            "a failing assert is reported": len(run_tests(lua, [bad])) == 1,
            "one failure among passes is still reported": len(run_tests(lua, [good, bad])) == 1,
        }
    checks["the test directory holds tests"] = bool(sorted(TESTS_DIR.glob("*.lua")))
    for name, ok in checks.items():
        print(f"{'PASS' if ok else 'FAIL'} {name}")
    return 0 if all(checks.values()) else 1


def main(argv: list[str]) -> int:
    lua = shutil.which("lua5.1")
    if lua is None:
        print("SKIPPED (NOT A PASS): lua5.1 not installed, no AI lab host test was run")
        return 0
    if argv == ["--selftest"]:
        return selftest(lua)
    if argv:
        print(f"usage: {Path(__file__).name} [--selftest]", file=sys.stderr)
        return 2
    tests = sorted(TESTS_DIR.glob("*.lua"))
    if not tests:
        print(f"FAIL no tests under {TESTS_DIR}")
        return 1
    failures = run_tests(lua, tests)
    for line in failures:
        print(f"FAIL {line}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
