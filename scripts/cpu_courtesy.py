"""The Python half of `scripts/lib/cpu-courtesy.sh`: make a batch script yield to the user.

`cpu-courtesy.sh` covers what `check.sh` runs. A script an agent runs on its own never passes
through it, and the cupcake suites are the ones that matter: each case starts a `cupcake eval`,
which compiles the whole policy bundle to WebAssembly with `opa build`, a Go program that starts a
thread per core. Measured 2026-10-16: an agent running `test-cupcake-hook-shim.py` and
`test-cupcake-policies.py` directly, with nothing capping them, drove the load average to 93 on 16
cores while the user played two games.

So these scripts cap how much of the machine they can take, at startup, whatever they inherited:
idle-class I/O, an affinity mask of `cores / ER_JOB_DIVISOR` (`ER_BUILD_JOBS` overrides), which
the suites' `sched_getaffinity`-sized pools already read, and `GOMAXPROCS=1` so each `opa build`
keeps to one thread and the pool is the only parallelism. A run inside `check.sh` has had its own
courtesy applied already (`ER_CPU_COURTESY_APPLIED`) and is left alone, so the mask is not halved
twice.

They do not lower their priority, unlike `cpu_courtesy` in the shell library: no nice floor and no
`SCHED_IDLE`. Every script that calls this times its cupcake, opa or hook calls against fixed caps
(20-30 s), and a lowered priority starves those calls past the caps while the cores are busy.
Measured 2026-11-29 with `scripts/bench-cpu-courtesy.py`, 8 busy loops at the agent's own nice -4
on its 4 cores, 3 runs per setting: `test-live-er-run-signal.py` took 4.4-8.6 s with no courtesy,
with idle I/O, with the 2-core cap, with `GOMAXPROCS=1` and with all three; nice 10 alone took
16-30 s, and with `SCHED_IDLE` it got 0.05 s of CPU in 60 s. `test-commit-authorization-signal.py`
took 25-30 s with those three settings and with none, and every run at nice 10 alone was killed at
60 s, having had 2.8 of the 17.8 CPU-seconds it needs. The threads it competes with in practice run
at nice -4 to -8 (sampled the same day), so a nice 10 task gets 2-4% of a contended core. The cap
and the single Go thread are what bound the load the 2026-10-16 runs caused; priority bought none
of that and cost the suites their verdicts.

Every step is best effort: a refused call leaves the process as it was and never fails the script.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys


def _int_env(name: str, default: int) -> int:
    try:
        return int(os.environ.get(name, default))
    except ValueError:
        return default


def apply(who: str, *, quiet: bool = False) -> None:
    """Cap the parallelism and I/O class of this process and everything it starts.

    The priority is left as inherited; the module docstring has the measurement behind that.
    """
    if os.environ.get("ER_CPU_COURTESY_APPLIED"):
        return
    divisor = max(1, _int_env("ER_JOB_DIVISOR", 2))
    try:
        mask = sorted(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        mask = list(range(os.cpu_count() or 4))
    cap = _int_env("ER_BUILD_JOBS", 0) or max(1, len(mask) // divisor)
    cap = min(cap, len(mask))

    os.environ["ER_CPU_COURTESY_APPLIED"] = who
    os.environ["CARGO_BUILD_JOBS"] = str(cap)
    os.environ.setdefault("SWEEP_JOBS", str(cap))
    os.environ.setdefault("GOMAXPROCS", "1")

    try:
        os.sched_setaffinity(0, mask[:cap])
    except (AttributeError, OSError):
        pass
    if shutil.which("ionice"):
        try:
            subprocess.run(
                ["ionice", "-c", "3", "-p", str(os.getpid())],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
                timeout=5,
            )
        except (OSError, subprocess.TimeoutExpired):
            pass
    if not quiet:
        print(
            f"[{who}] cpu courtesy: {cap} of {len(mask)} cores, idle I/O, "
            f"GOMAXPROCS={os.environ['GOMAXPROCS']}, priority as inherited (nice {os.nice(0)}); "
            "override with ER_BUILD_JOBS, see scripts/cpu_courtesy.py",
            file=sys.stderr,
        )
