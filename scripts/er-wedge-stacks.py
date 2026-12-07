#!/usr/bin/env python3
"""Name the code a WEDGED ELDEN RING is parked in, without attaching a debugger.

Why this exists
---------------
On 2026-08-29 the game stopped rendering ~12 s into boot with every thread asleep and zero CPU,
and four consecutive hypotheses about the cause were tested by rebuilding, relaunching, and
watching the same number come back. Each cost minutes and falsified exactly one guess. The
process was sitting right there the whole time with the answer in its stacks.

This reads them. No `frida.attach` -- that kills this target (bd
`frida-attach-kills-wine-eldenring-use-proc-mem-2026-08-12`) -- and no ptrace stop: it opens
`/proc/<pid>/mem` and scans each thread's stack for values that land inside the game image, the
same poor-man's unwind `er-crash-logging` uses for its `callers=` line. A scanned stack contains
dead frames as well as live ones, so a hit is a candidate, not a call stack; what makes it useful
is that the candidates cluster, and an address on many threads at once is where they are waiting.
Each thread's stack pointer comes from `/proc/<pid>/task/<tid>/syscall`, which only a thread
blocked in a syscall exposes. The /proc reads themselves live in `er_run_lib`.

Modes
-----
(default)        one scan: game-image addresses across every thread's stack, ranked by how many
                 threads hold each.
--until-wedged   polls total process CPU and only dumps once it flatlines, because a dump taken
                 while the game is still working describes a game that is working. The flatline
                 threshold is deliberately strict: a boot that is merely slow still burns hundreds
                 of ticks a second.
--per-thread     one block per thread: its comm, wchan and the frames its stack reaches, each named
                 as `eldenring.exe+rva`, `ersc.dll+rva` or `<mapping>@base+off` for any executable
                 mapping. The threads whose stacks reach the game or a mod DLL print first. The
                 report is also written to --out. For a fully deadlocked game, where a Frida walker
                 (`scripts/er-frida-stall-walk.py`) cannot run its agent at all: measured 2026-09-08,
                 `session.create_script` timed out against a game whose 130 threads were all parked.
--sample         one thread (--tid, default the main thread), sampled --samples times at syscall
                 boundaries, reporting every address inside a mapped PE module by how many samples
                 held it. Frequency across samples separates the real frames from stale slots.
                 gdb/eu-stack cannot unwind Wine's PE frames -- there is no eh_frame for a PE image
                 mapped by Wine -- so this is the practical unwind for a spinning main thread.

The live thread-death recorder, with its gdb tier, is `scripts/wine-thread-death-watch.py`.

eldenring.exe maps at 0x140000000, which is also the Ghidra dump base with shift 0, so a reported
eldenring.exe address can be fed straight to `scripts/ghidra/q.py`.

Usage
    python3 scripts/er-wedge-stacks.py --pid 12345
    python3 scripts/er-wedge-stacks.py --until-wedged --max-seconds 25
    python3 scripts/er-wedge-stacks.py --per-thread [--pid 1234] [--out DIR]
    python3 scripts/er-wedge-stacks.py --sample [--pid 1234] [--tid TID] [--samples N]
                                       [--window <bytes>] [--budget S] [--all-modules]
    python3 scripts/er-wedge-stacks.py --selftest
"""

from __future__ import annotations

import argparse
import collections
import glob
import os
import pathlib
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import er_run_lib  # noqa: E402 -- sibling module, found through the line above

# The game image, as mapped by Wine. Every ELDEN RING code address falls in here.
IMAGE_LO = 0x140000000
IMAGE_HI = 0x148000000
# Bytes of stack read above each thread's stack pointer. A frame chain deep enough to be
# interesting fits comfortably; reading more mostly adds dead frames from earlier calls.
STACK_WINDOW = 0x10000
# Total process CPU ticks over one sample period at or below which the game counts as wedged.
# A game that is merely loading slowly still burns hundreds; this is "doing nothing at all".
WEDGED_TICKS = 3
# Sample period for the CPU flatline test.
SAMPLE_SECONDS = 3.0

# --per-thread: bases that are fixed for this target, so a frame in one of them is named rather
# than left bare. Mod DLLs land in the Wine DLL arena and are discovered from `maps` instead.
KNOWN_BASES = [(0x140000000, 0x146000000, "eldenring.exe"), (0x180000000, 0x180400000, "ersc.dll")]
# --per-thread: how much stack to scan per thread. Deep enough to cross the game's task frames
# into a mod DLL, small enough that 130 threads stay inside the shell budget.
PER_THREAD_STACK_BYTES = 0x2000
FRAMES_PER_THREAD = 24

# --sample: modules worth reporting by default: the game, the mods, and the loaders that actually
# appear in game-thread stacks. Everything else is noise.
DEFAULT_INTEREST = (
    "eldenring.exe",
    "ersc.dll",
    "me3_mod_host.dll",
    "eossdk-win64-shipping.dll",
    "oo2core_6_win64.dll",
    "steamclient64.dll",
    "lsteamclient.dll",
    "steam_api64.dll",
    "d3d12core.dll",
    "dxgi.dll",
    "GameOverlayRenderer64.dll",
)


def game_pid() -> int | None:
    """The running `eldenring.exe`, by comm (`er_run_lib.game_pid`).

    Deliberately name-only. The prefix and appid rules in `scripts/er-teardown.py` both go false
    for a game launched through the Steam Linux Runtime -- its exe and cwd are inside the bwrap
    container -- and that false negative has already cost two diagnoses.
    """
    return er_run_lib.game_pid()


def cpu_ticks(pid: int) -> int | None:
    """utime + stime for the whole process."""
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8") as handle:
            fields = handle.read().split()
    except OSError:
        return None
    try:
        return int(fields[13]) + int(fields[14])
    except (IndexError, ValueError):
        return None


def thread_stack_pointer(pid: int, tid: str) -> int | None:
    """The thread's SP, or None for a thread that is `running` (a wedged process has none)."""
    return er_run_lib.thread_syscall(pid, tid)["sp"]


def scan_stacks(pid: int) -> dict[int, list[str]]:
    """`{game-image address: [tid, ...]}` over every readable thread stack."""
    hits: dict[int, list[str]] = {}
    mem = er_run_lib.open_process_memory(pid)
    if mem is None:
        print(f"no readable thread memory for pid {pid}", file=sys.stderr)
        return hits
    with mem:
        for task in er_run_lib.live_threads(pid):
            tid = os.path.basename(task)
            sp = thread_stack_pointer(pid, tid)
            if not sp:
                continue
            try:
                mem.seek(sp)
                buf = mem.read(STACK_WINDOW)
            except OSError:
                continue
            for _offset, value in er_run_lib.stack_qwords(buf):
                if IMAGE_LO <= value < IMAGE_HI:
                    hits.setdefault(value, []).append(tid)
    return hits


def wait_for_wedge(pid: int, max_seconds: float) -> tuple[bool, dict[int, list[str]]]:
    """Poll until the process stops burning CPU. Returns (wedged, the most recent stack scan).

    Snapshot every sample, and keep the last one that worked. Detect-then-scan is always too late
    here: measured 2026-08-29, the game flatlines and then exits within seconds, and three
    consecutive attempts to scan after the flatline found `/proc/<pid>/mem` already gone. A scan
    from the sample before it died is worth infinitely more than a perfect scan of nothing.
    """
    deadline = time.monotonic() + max_seconds
    last: dict[int, list[str]] = {}
    while time.monotonic() < deadline:
        before = cpu_ticks(pid)
        time.sleep(SAMPLE_SECONDS)  # the sample period of a measurement, not a synchronisation
        after = cpu_ticks(pid)
        if before is None or after is None:
            print("process exited -- reporting the last snapshot taken before it did")
            return True, last
        burned = after - before
        snapshot = scan_stacks(pid)
        if snapshot:
            last = snapshot
        print(f"  cpu_ticks_in_{SAMPLE_SECONDS:g}s={burned} stack_hits={len(snapshot)}")
        if burned <= WEDGED_TICKS:
            return True, last
    return False, last


def leader_state(pid: int) -> str:
    """The thread-group leader's process state letter, or `?`."""
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8") as handle:
            return handle.read().split()[2]
    except (OSError, IndexError):
        return "?"


def report(pid: int, hits: dict[int, list[str]], top: int) -> None:
    state = leader_state(pid)
    note = "  <-- MAIN THREAD HAS EXITED; the workers below are idle, not stuck" if state == "Z" else ""
    print(f"pid {pid}: leader state {state}{note}")
    print(f"pid {pid}: {len(hits)} distinct game-image address(es) across the thread stacks")
    ranked = sorted(hits.items(), key=lambda item: (-len(item[1]), item[0]))
    for address, tids in ranked[:top]:
        rva = address - IMAGE_LO
        print(f"  0x{address:x}  rva 0x{rva:x}  on {len(tids):3d} thread(s)")
    if len(ranked) > top:
        print(f"  ... {len(ranked) - top} more, not shown")


# ---------------------------------------------------------------------------------------------
# --per-thread
# ---------------------------------------------------------------------------------------------


def mappings(pid: int) -> list:
    """`(low, high, perms, name)` per mapping, or [] when the maps cannot be read."""
    try:
        return er_run_lib.memory_regions(pid)
    except OSError:
        return []


def attribute(address: int, maps: list) -> str | None:
    """Name an address, or return None when it is not inside anything executable."""
    for low, high, name in KNOWN_BASES:
        if low <= address < high:
            return f"{name}+0x{address - low:x}"
    for low, high, perms, name in maps:
        if low <= address < high and "x" in perms:
            return f"{name or 'anon'}@0x{low:x}+0x{address - low:x}"
    return None


def walk(pid: int, maps: list) -> list:
    """One row per thread, zombies included: comm, wchan, pc, sp and the attributed frames."""
    rows = []
    mem = er_run_lib.open_process_memory(pid)
    if mem is None:
        print(f"cannot read /proc/{pid}/mem: no readable thread memory", file=sys.stderr)
        return rows
    task = pathlib.Path("/proc") / str(pid) / "task"
    for entry in sorted(task.iterdir(), key=lambda e: int(e.name)):
        tid = int(entry.name)
        try:
            comm = (entry / "comm").read_text().strip()
            wchan = (entry / "wchan").read_text().strip()
        except OSError:
            continue
        syscall = er_run_lib.thread_syscall(pid, tid)
        sp, pc = syscall["sp"], syscall["pc"]
        frames = []
        if sp:
            try:
                mem.seek(sp)
                blob = mem.read(PER_THREAD_STACK_BYTES)
            except OSError:
                blob = b""
            seen = set()
            for _offset, value in er_run_lib.stack_qwords(blob):
                if value < 0x10000:
                    continue
                named = attribute(value, maps)
                if named is None or named in seen:
                    continue
                seen.add(named)
                frames.append(named)
                if len(frames) >= FRAMES_PER_THREAD:
                    break
        rows.append({"tid": tid, "comm": comm, "wchan": wchan, "pc": pc, "sp": sp, "frames": frames})
    mem.close()
    return rows


def interesting(row: dict) -> bool:
    """Whether a thread's stack reaches the game image or a mod DLL rather than only system code."""
    return any(
        frame.startswith(("eldenring.exe+", "ersc.dll+")) or "er_" in frame for frame in row["frames"]
    )


def render(pid: int, rows: list) -> str:
    hot = [row for row in rows if interesting(row)]
    lines = [
        f"proc stall walk -- pid {pid}, {len(rows)} threads, "
        f"{len(hot)} whose stack reaches the game or a mod DLL",
        "",
    ]
    for row in sorted(rows, key=lambda r: (not interesting(r), r["tid"])):
        head = f"--- {row['tid']} [{row['comm']}] wchan={row['wchan']}"
        if not interesting(row):
            lines.append(head + "  (system-only)")
            continue
        lines.append(head)
        for depth, frame in enumerate(row["frames"]):
            lines.append(f"      #{depth} {frame}")
    return "\n".join(lines) + "\n"


def per_thread(pid: int, out: pathlib.Path) -> int:
    text = render(pid, walk(pid, mappings(pid)))
    out.mkdir(parents=True, exist_ok=True)
    path = out / f"proc-stall-walk-{pid}.txt"
    path.write_text(text, encoding="utf-8")
    print(text)
    print(f"report {path}")
    return 0


# ---------------------------------------------------------------------------------------------
# --sample
# ---------------------------------------------------------------------------------------------


def read_modules(pid: int | str) -> "collections.OrderedDict[str, list[int]]":
    """Merge /proc/<pid>/maps into one span per backing file."""
    mods: "collections.OrderedDict[str, list[int]]" = collections.OrderedDict()
    for lo, hi, _perms, path in er_run_lib.memory_regions(int(pid)):
        name = path.strip()
        if not name or name.startswith("["):
            continue
        if name in mods:
            mods[name][0] = min(mods[name][0], lo)
            mods[name][1] = max(mods[name][1], hi)
        else:
            mods[name] = [lo, hi]
    return mods


def make_resolver(mods, interest, all_modules: bool):
    # Sorted spans + bisect would be tidier, but the module count is ~120 and the
    # hot loop is dominated by the /proc/mem read, so a linear scan is fine.
    spans = []
    for name, (lo, hi) in mods.items():
        base = os.path.basename(name)
        if all_modules or base in interest:
            spans.append((lo, hi, base))

    def resolve(addr: int):
        for lo, hi, base in spans:
            if lo <= addr < hi:
                return base, addr - lo
        return None, 0

    return resolve


def sample(pid: int | str, tid: int | str, nsamples: int, window: int, resolve, budget: float):
    """Collect nsamples stack windows, return (count, Counter of frames, first raw dump).

    The retry path yields the timeslice (`os.sched_yield`) rather than sleeping. There is no
    readiness primitive for "the target thread entered a syscall", and a sleep would be the wrong
    shape anyway: what this loop needs is for the other thread to be scheduled, which is exactly
    what a yield asks for. `budget` is a wall-clock ceiling so a thread that never leaves userspace
    ends the sampler instead of spinning forever.
    """
    frames: collections.Counter = collections.Counter()
    ordered_example = []
    got = 0
    deadline = time.time() + budget
    with open(f"/proc/{pid}/mem", "rb", 0) as mem:
        while got < nsamples and time.time() < deadline:
            syscall = er_run_lib.thread_syscall(pid, tid)
            if syscall["state"] == "gone":
                break
            # "running" means the task is on-CPU in userspace and the kernel will not hand out its
            # registers. Only a syscall stop exposes sp/pc, so poll until we catch one.
            sp = syscall["sp"]
            if not sp:
                os.sched_yield()
                continue
            try:
                mem.seek(sp)
                buf = mem.read(window)
            except OSError:
                os.sched_yield()
                continue
            if not buf:
                os.sched_yield()
                continue
            got += 1
            seq = []
            for off, val in er_run_lib.stack_qwords(buf):
                mod, delta = resolve(val)
                if mod is not None:
                    seq.append((off, f"{mod}+0x{delta:x}", val))
            for _off, label, _val in seq:
                frames[label] += 1
            if not ordered_example:
                ordered_example = seq
    return got, frames, ordered_example


def sample_report(pid: int, tid: int, samples: int, window: int, budget: float, all_modules: bool) -> int:
    if not os.path.isdir(f"/proc/{pid}/task/{tid}"):
        print(f"no such thread: /proc/{pid}/task/{tid}", file=sys.stderr)
        return 2
    resolve = make_resolver(read_modules(pid), DEFAULT_INTEREST, all_modules)
    got, frames, example = sample(pid, tid, samples, window, resolve, budget)
    if got == 0:
        print("caught no syscall stop -- the thread never left userspace during the budget.")
        return 1
    print(f"pid={pid} tid={tid} samples={got} window=0x{window:x}")
    print("=== PE addresses present on the stack, by sample frequency ===")
    for label, count in frames.most_common(40):
        print(f"  {count:4d}/{got}  {label}")
    print()
    print("=== one raw window, in stack order (sp -> higher) ===")
    for off, label, val in example[:40]:
        print(f"  sp+0x{off:<5x} 0x{val:012x}  {label}")
    return 0


def selftest() -> int:
    """Exercise the parsing on this process, where the answers are knowable, and the per-thread
    attribution and ordering on recorded rows."""
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r}, want {want!r}")

    me = os.getpid()
    check("cpu_ticks reads a live pid", cpu_ticks(me) is not None, True)
    check("cpu_ticks refuses a dead pid", cpu_ticks(2**30), None)
    # This process has at least one thread, and its SP parses or it is `running` (which parses to
    # None). Either is a pass; a crash is not.
    for task in glob.glob(f"/proc/{me}/task/*")[:4]:
        thread_stack_pointer(me, os.path.basename(task))
    check("game_pid returns an int or None", isinstance(game_pid(), (int, type(None))), True)
    # The image window must be the game's and not, say, a heap range.
    check("image window is 128MB", IMAGE_HI - IMAGE_LO, 0x8000000)
    check("wedged threshold is strict", WEDGED_TICKS <= 5, True)

    # --per-thread
    maps = [(0x7F0000000000, 0x7F0000010000, "r-xp", "/usr/lib/libc.so")]
    check("eldenring.exe is named", attribute(0x140010043, maps), "eldenring.exe+0x10043")
    check("ersc.dll is named", attribute(0x180025850, maps), "ersc.dll+0x25850")
    check("an executable mapping is named", attribute(0x7F0000000100, maps),
          "/usr/lib/libc.so@0x7f0000000000+0x100")
    check("a small integer is not a frame", attribute(0x1234, maps), None)
    rows = [
        {"tid": 1, "comm": "eldenring.exe", "wchan": "futex_wait", "pc": 1, "sp": 1,
         "frames": ["/usr/lib/libc.so@0x0+0x1"]},
        {"tid": 2, "comm": "eldenring.exe", "wchan": "ntsync_schedule", "pc": 1, "sp": 1,
         "frames": ["ersc.dll+0x25850", "eldenring.exe+0x26d7de5"]},
    ]
    check("interest filter", (interesting(rows[0]), interesting(rows[1])), (False, True))
    text = render(7, rows)
    check("the interesting thread is printed first", text.index("--- 2 ") < text.index("--- 1 "), True)
    check("frames reach the report", "ersc.dll+0x25850" in text, True)
    own_rows = walk(me, mappings(me))
    check("the per-thread walk lists this process's threads", len(own_rows) >= 1, True)
    # These walkers must never write to the target: the only handle they open is read-only.
    import inspect

    check("the shared mem handle stays read-only",
          '"rb"' in inspect.getsource(er_run_lib.open_process_memory), True)
    write_mode = '"r' + '+b"'  # spelled in two halves so this line does not match itself
    check("this tool opens nothing for writing", write_mode not in pathlib.Path(__file__).read_text(), True)

    # --sample: this interpreter itself proves the /proc plumbing end to end.
    mods = read_modules(me)
    check("modules parse from own maps", bool(mods), True)
    if mods:
        resolve = make_resolver(mods, (), all_modules=True)
        exe = os.path.realpath(f"/proc/{me}/exe")
        check("own exe is in the parsed maps",
              any(os.path.basename(exe) == os.path.basename(n) for n in mods), True)
        lo = next(iter(mods.values()))[0]
        check("the resolver maps a known base to +0x0", resolve(lo), (os.path.basename(next(iter(mods))), 0))
        check("an uninteresting module is not resolved by default",
              make_resolver(mods, DEFAULT_INTEREST, all_modules=False)(lo)[0]
              in (None, *DEFAULT_INTEREST), True)

    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--pid", type=int, help="target pid (default: the running eldenring.exe)")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--until-wedged",
        action="store_true",
        help="poll CPU first and only dump once the process flatlines",
    )
    mode.add_argument("--per-thread", action="store_true",
                      help="every thread's attributed frames, written to --out as well")
    mode.add_argument("--sample", action="store_true",
                      help="sample one thread's PE frames at syscall boundaries")
    mode.add_argument("--selftest", action="store_true")
    parser.add_argument("--max-seconds", type=float, default=25.0)
    parser.add_argument("--top", type=int, default=25)
    parser.add_argument("--out", type=pathlib.Path, default=pathlib.Path.home() / ".cache" / "er-frida",
                        help="--per-thread report directory")
    parser.add_argument("--tid", type=int, default=None, help="--sample thread id (default: the main thread)")
    parser.add_argument("--samples", type=int, default=14, help="--sample count")
    parser.add_argument("--window", type=lambda s: int(s, 0), default=0x6000,
                        help="--sample stack bytes to read above sp")
    parser.add_argument("--budget", type=float, default=20.0,
                        help="--sample seconds to spend catching syscall stops")
    parser.add_argument("--all-modules", action="store_true",
                        help="--sample: report every mapped module, not just the interesting ones")
    args = parser.parse_args()

    if args.selftest:
        return selftest()

    pid = args.pid or game_pid()
    if pid is None:
        print("no eldenring.exe running", file=sys.stderr if (args.per_thread or args.sample) else sys.stdout)
        return 1
    if args.per_thread:
        return per_thread(pid, args.out)
    if args.sample:
        return sample_report(pid, args.tid or pid, args.samples, args.window, args.budget, args.all_modules)
    if args.until_wedged:
        wedged, snapshot = wait_for_wedge(pid, args.max_seconds)
        if not wedged and not snapshot:
            print("still burning CPU -- not wedged, nothing to dump")
            return 1
        report(pid, snapshot, args.top)
        return 0
    report(pid, scan_stacks(pid), args.top)
    return 0


if __name__ == "__main__":
    sys.exit(main())
