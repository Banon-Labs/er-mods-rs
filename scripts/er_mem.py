"""The system's available memory, and the wait a long run makes for it to come back.

A run of hours shares this machine with the user, who will at some point use a lot of memory
(AGENTS.md, 2026-11-18). So the long runs -- attack similarity's pool, the resume wrapper, the
true-combo table's workers, the PvP ranking's `--units` scheduler and the board generator's shard
plan -- read `MemAvailable` before they start work, and pause rather than end when it is short.
Five scripts each had their own reader of `/proc/meminfo`, in three shapes; this is the one.

The kernel has no event for memory coming back: PSI triggers fire when stalls pass a threshold,
never when they fall below one. So `wait_for_memory` re-reads at the caller's poll period, which is
why `scripts/check-no-timeouts.py` lists this file beside the runs that wait.
"""

from __future__ import annotations

import re
import time

GIB = 2**30
MEMINFO = "/proc/meminfo"
_MEM_AVAILABLE = re.compile(r"^MemAvailable:\s+(\d+) kB$", re.M)


def parse_mem_available(text: str) -> int | None:
    """`MemAvailable` in bytes from `/proc/meminfo` text (local or a remote host's), or None when it
    has no such line."""
    match = _MEM_AVAILABLE.search(text)
    return int(match[1]) * 1024 if match else None


def mem_available(path: str = MEMINFO) -> int | None:
    """This machine's `MemAvailable` in bytes, or None where `/proc/meminfo` has none or cannot be
    read."""
    try:
        with open(path) as handle:
            return parse_mem_available(handle.read())
    except (OSError, ValueError):
        return None


def mem_available_gib(path: str = MEMINFO) -> float | None:
    """`mem_available` in GiB, or None."""
    available = mem_available(path)
    return None if available is None else available / GIB


def memory_low(min_free_gib: float, path: str = MEMINFO) -> bool:
    """Whether less than `min_free_gib` is available. An unreadable figure counts as enough, so a
    machine without `MemAvailable` runs rather than waits forever. (A figure of exactly 0 counts as
    unreadable too: this is the `(available or min_free) < min_free` test the runs always made.)"""
    return (mem_available_gib(path) or min_free_gib) < min_free_gib


def wait_for_memory(min_free_gib: float, poll_s: float, sleep=time.sleep, path: str = MEMINFO) -> float:
    """Block until at least `min_free_gib` is available, re-reading every `poll_s`. Returns the
    seconds spent waiting (a multiple of `poll_s`, 0 when memory was already there)."""
    waited = 0.0
    while memory_low(min_free_gib, path):
        sleep(poll_s)
        waited += poll_s
    return waited


def selftest() -> int:
    import os
    import tempfile

    failures: list[str] = []

    def check(label: str, ok: bool) -> None:
        print(("  ok   " if ok else "  FAIL ") + label)
        if not ok:
            failures.append(label)

    zerk = "MemTotal:       15728640 kB\nMemFree:          401204 kB\nMemAvailable:    7340032 kB\n"
    check("MemAvailable parses to bytes", parse_mem_available(zerk) == 7 * GIB)
    check("text without the line answers None", parse_mem_available("MemTotal: 1 kB\n") is None)
    check("this machine's figure reads", isinstance(mem_available(), (int, type(None))))
    with tempfile.TemporaryDirectory() as raw:
        path = os.path.join(raw, "meminfo")
        with open(path, "w") as handle:
            handle.write(zerk)
        check("GiB is bytes / 2**30", mem_available_gib(path) == 7.0)
        check("7 GiB is low against 8", memory_low(8.0, path) and not memory_low(4.0, path))
        check("a missing file answers None and is never low",
              mem_available(os.path.join(raw, "gone")) is None and not memory_low(8.0, os.path.join(raw, "gone")))
        naps: list[float] = []

        def nap(seconds: float) -> None:
            # Memory comes back after the second wait.
            naps.append(seconds)
            if len(naps) == 2:
                with open(path, "w") as handle:
                    handle.write(zerk.replace("7340032", "9437184"))

        check("the wait returns once memory is back, and says how long it waited",
              wait_for_memory(8.0, 30, sleep=nap, path=path) == 60 and naps == [30, 30])
        check("no wait when memory is already there", wait_for_memory(8.0, 30, sleep=nap, path=path) == 0)
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    import sys

    sys.exit(selftest() if sys.argv[1:] == ["--selftest"] else 2)
