#!/usr/bin/env python3
"""Time a suite under each `cpu_courtesy` setting on its own.

A courtesy can lower a process's priority (nice 10, `SCHED_IDLE`) or cap what it takes (idle-class
I/O, half the cores, `GOMAXPROCS=1`). This runs a suite once per setting, alone, plus none and all,
so the cost of each can be told apart; it is how `scripts/cpu_courtesy.py` came to keep only the
caps (2026-11-29). Configurations are interleaved round-robin, so a change in the
machine's load reaches every one of them alike, and each record carries the load average.

The child runs with `ER_CPU_COURTESY_APPLIED` set, so the suite's own `apply()` does nothing, and
this driver applies exactly the chosen settings to the child before it starts. The child wraps
`subprocess.run` to time each call, because the suites' caps (25 s) are per call, then runs the
suite as `__main__`.

    python3 scripts/bench-cpu-courtesy.py OUT.jsonl runs suite [suite ...] [--configs a,b,...]
"""

from __future__ import annotations

import argparse
import json
import os
import resource
import signal
import subprocess
import sys
import time
from pathlib import Path

CONFIGS = {
    "none": set(),
    "nice10": {"nice"},
    "ionice": {"ionice"},
    "cap2": {"cap"},
    "gomax1": {"gomax"},
    "sched_idle": {"sched_idle"},
    "no_nice": {"ionice", "cap", "gomax"},
    "full_no_si": {"nice", "ionice", "cap", "gomax"},
    "full": {"nice", "ionice", "cap", "gomax", "sched_idle"},
}

WRAPPER = r"""
import json, runpy, subprocess, sys, time
calls = []
orig = subprocess.run
def run(*a, **k):
    t = time.monotonic()
    try:
        return orig(*a, **k)
    finally:
        argv = a[0] if a else k.get("args")
        head = argv[0] if isinstance(argv, (list, tuple)) else argv
        calls.append((round(time.monotonic() - t, 2), str(head)[-40:]))
subprocess.run = run
suite = sys.argv[1]
sys.argv = [suite]
code = 0
try:
    runpy.run_path(suite, run_name="__main__")
except SystemExit as e:
    code = e.code if isinstance(e.code, int) else (0 if e.code is None else 1)
except BaseException as e:
    print("WRAPPER-EXC", repr(e)[:300], file=sys.stderr)
    code = 99
calls.sort(reverse=True)
print("BENCH-CALLS " + json.dumps({"n": len(calls), "top3": calls[:3]}), file=sys.stderr)
sys.exit(code)
"""


def preexec(settings: set[str]):
    def fn() -> None:
        mask = sorted(os.sched_getaffinity(0))
        if "cap" in settings:
            os.sched_setaffinity(0, mask[: max(1, len(mask) // 2)])
        if "nice" in settings:
            cur = os.nice(0)
            if cur < 10:
                os.nice(10 - cur)
        if "sched_idle" in settings:
            os.sched_setscheduler(0, os.SCHED_IDLE, os.sched_param(0))

    return fn


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("runs", type=int)
    ap.add_argument("suites", nargs="+")
    ap.add_argument("--configs", default=",".join(CONFIGS))
    ap.add_argument("--contend", type=int, default=0,
                    help="busy loops to run on this process's own cores, at its own priority, for the "
                         "whole bench: a stand-in for a game holding those cores")
    ap.add_argument("--run-cap", type=float, default=0, help="give up on one suite run after this many s")
    args = ap.parse_args()
    names = args.configs.split(",")
    loops = [subprocess.Popen([sys.executable, "-c", "while True: pass"]) for _ in range(args.contend)]
    try:
        return bench(args, names)
    finally:
        for p in loops:
            p.kill()
            p.wait()


def bench(args: argparse.Namespace, names: list[str]) -> int:
    with open(args.out, "a", encoding="utf-8") as out:
        for r in range(args.runs):
            for suite in args.suites:
                suite_path = Path(suite).resolve()
                for name in names:
                    settings = CONFIGS[name]
                    env = dict(os.environ, ER_CPU_COURTESY_APPLIED="bench")
                    env.pop("GOMAXPROCS", None)
                    if "gomax" in settings:
                        env["GOMAXPROCS"] = "1"
                    cmd = [sys.executable, "-c", WRAPPER, str(suite_path)]
                    if "ionice" in settings:
                        cmd = ["ionice", "-c", "3", *cmd]
                    load0 = os.getloadavg()[0]
                    ru0 = resource.getrusage(resource.RUSAGE_CHILDREN)
                    t = time.monotonic()
                    # Its own session, so a run over the cap is killed with every cupcake it started.
                    proc = subprocess.Popen(cmd, env=env, preexec_fn=preexec(settings), stdout=subprocess.PIPE,
                                            stderr=subprocess.PIPE, text=True, cwd=suite_path.parents[1],
                                            start_new_session=True)
                    try:
                        so, se = proc.communicate(timeout=args.run_cap or None)
                    except subprocess.TimeoutExpired:
                        os.killpg(proc.pid, signal.SIGKILL)
                        so, se = proc.communicate()
                        se += "\nBENCH-RUN-CAP"
                    p = subprocess.CompletedProcess(cmd, proc.returncode, so, se)
                    wall = time.monotonic() - t
                    ru1 = resource.getrusage(resource.RUSAGE_CHILDREN)
                    cpu = (ru1.ru_utime - ru0.ru_utime) + (ru1.ru_stime - ru0.ru_stime)
                    calls = {}
                    for line in p.stderr.splitlines():
                        if line.startswith("BENCH-CALLS "):
                            calls = json.loads(line[len("BENCH-CALLS "):])
                    rec = {"run": r, "suite": suite_path.name, "config": name, "rc": p.returncode,
                           "wall": round(wall, 2), "cpu": round(cpu, 2), "load1_before": round(load0, 1),
                           "load1_after": round(os.getloadavg()[0], 1), "n_calls": calls.get("n"),
                           "top3": calls.get("top3"), "contend": args.contend, "run_cap_hit": "BENCH-RUN-CAP" in se,
                           "time": time.strftime("%H:%M:%S")}
                    if p.returncode != 0:
                        rec["tail"] = (p.stdout + p.stderr)[-600:]
                    out.write(json.dumps(rec) + "\n")
                    out.flush()
                    print(json.dumps({k: rec[k] for k in ("run", "suite", "config", "rc", "wall", "cpu",
                                                          "load1_before", "top3")}), flush=True)
    print("BENCH-DONE", flush=True)
    return 0



if __name__ == "__main__":
    sys.exit(main())
