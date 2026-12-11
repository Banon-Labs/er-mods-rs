"""Run a child under a wall-clock window, and tell a starved process tree from a hung one.

A plain `timeout=30` measures wall time, which says nothing about the child when the machine is
busy. The policy stage runs under `scripts/lib/cpu-courtesy.sh` (nice 10, `SCHED_IDLE`, idle
I/O), so while anything at normal priority keeps the cores busy its `cupcake eval` children get
next to no CPU. A pre-push at load average 57 on 16 cores (`/proc/pressure/cpu` some avg10=86)
failed `deny-gh-pr-edit-heredoc-substitution-body-without-footer` as "timed out after 30s twice,
the second time running alone -- a hang, not load". "Alone" meant alone among the suite's
workers, not on the machine, and the same case took 0.6-1.2 s wall and 2.0-2.4 CPU-seconds when
timed on its own at load 52-59, under `SCHED_IDLE` and without it.

So a window that expires is judged by the tree's own state over its last seconds:

- **hung**: no thread of the tree wanted a CPU in most samples. It is blocked on a lock, a pipe or
  the network, and more time will not help. Killed and raised.
- **spinning**: it wanted a CPU and got at least `SPIN_SHARE` of a core averaged over the window,
  yet did not answer. An evaluation costs a few CPU-seconds, so this is a loop. Killed and raised.
- **starved**: it wanted a CPU and got less than that. It is given another window, up to
  `MAX_WINDOWS`; past them it is killed and raised as starved, never as hung, so a red gate
  says which it was.

Each window is a `communicate` with a timeout of at most 30 s (scripts/check-no-timeouts.py);
the samples are short `communicate` calls too, so nothing here sleeps.
"""

from __future__ import annotations

import contextlib
import os
import signal
import subprocess
import sys
from collections.abc import Callable
from pathlib import Path

# The callers' wall-clock window per attempt, at most 30 s.
WINDOW_SECONDS = 25
# How many windows a starved tree is given before it is reported as starved.
MAX_WINDOWS = 8
# The last `SAMPLES` * `SAMPLE_SECONDS` of each window are spent sampling the tree's thread states.
SAMPLES = 5
SAMPLE_SECONDS = 1
# A tree is wanting CPU when a thread of it was runnable in at least this share of the samples.
WANTING_SHARE = 0.4
# A tree that got this share of one core over a window without answering is spinning. One
# `cupcake eval` costs 2-4 CPU-seconds (measured with RUSAGE_CHILDREN), far below half a core
# for 25 s.
SPIN_SHARE = 0.5

CLOCK_TICKS = os.sysconf("SC_CLK_TCK")

# (cpu_seconds_of_the_tree, any_thread_runnable) for a root pid.
Probe = Callable[[int], tuple[float, bool]]


class NoAnswer(subprocess.TimeoutExpired):
    """The child did not answer; `verdict` is "hung", "spinning" or "starved", `detail` why."""

    def __init__(self, cmd, timeout, output, stderr, verdict: str, detail: str):
        super().__init__(cmd, timeout, output, stderr)
        self.verdict = verdict
        self.detail = detail

    def __str__(self) -> str:
        return f"{self.verdict}: {self.detail}"


def _proc_stat(pid: int) -> list[str] | None:
    """`/proc/<pid>/stat` fields after the command name, or None once the process is gone."""
    try:
        raw = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return None
    # The command name is parenthesised and may itself contain spaces or parentheses.
    return raw[raw.rindex(")") + 2 :].split()


def _tree(root: int) -> dict[int, list[str]]:
    """Stat fields of `root` and every live descendant, by pid."""
    parent_of: dict[int, int] = {}
    stats: dict[int, list[str]] = {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        fields = _proc_stat(int(entry.name))
        if fields is None:
            continue
        stats[int(entry.name)] = fields
        parent_of[int(entry.name)] = int(fields[1])
    members = {root} if root in stats else set()
    grew = True
    while grew:
        grew = False
        for pid, ppid in parent_of.items():
            if ppid in members and pid not in members:
                members.add(pid)
                grew = True
    return {pid: stats[pid] for pid in members}


def _wants_cpu(pid: int) -> bool:
    """Whether any thread of pid is runnable (`R`) or in uninterruptible I/O (`D`).

    Per thread, not per process: cupcake's main thread sleeps on a futex while its workers do
    the evaluation, so the process line alone reads `S` for a tree that is starved. `D` counts
    because the gates also run under idle I/O priority, where waiting for the disk is starvation
    too.
    """
    try:
        tasks = list(Path(f"/proc/{pid}/task").iterdir())
    except OSError:
        return False
    for task in tasks:
        try:
            raw = (task / "stat").read_text()
        except OSError:
            continue
        if raw[raw.rindex(")") + 2 :].split()[0] in ("R", "D"):
            return True
    return False


def proc_probe(root: int) -> tuple[float, bool]:
    """CPU-seconds of the tree under `root` (reaped children included) and whether it wants CPU."""
    tree = _tree(root)
    # utime, stime and the reaped children's cutime, cstime: fields 14-17 of stat, which are
    # 11-14 once the pid and command name are stripped.
    cpu = sum(sum(int(f) for f in fields[11:15]) for fields in tree.values()) / CLOCK_TICKS
    return cpu, any(_wants_cpu(pid) for pid in tree)


def cpu_pressure() -> str:
    """`/proc/pressure/cpu`'s `some avg10`, for the message; empty where PSI is absent."""
    try:
        first = Path("/proc/pressure/cpu").read_text().split("\n", 1)[0]
    except OSError:
        return ""
    for field in first.split():
        if field.startswith("avg10="):
            return f"cpu pressure some {field}"
    return ""


def judge(cpu_used: float, wanting: int, samples: int, window: float) -> str:
    """"hung", "spinning" or "starved" for a window that ended with no answer."""
    if samples <= 0 or wanting < WANTING_SHARE * samples:
        return "hung"
    if cpu_used >= SPIN_SHARE * window:
        return "spinning"
    return "starved"


def _kill_tree(proc: subprocess.Popen) -> None:
    # The whole tree: grandchildren hold the output pipes, so killing only the child would leave
    # communicate() waiting on them.
    for pid in _tree(proc.pid):
        with contextlib.suppress(OSError):
            os.kill(pid, signal.SIGKILL)


def _no_answer(proc: subprocess.Popen, argv, window: float, verdict: str, detail: str) -> NoAnswer:
    _kill_tree(proc)
    stdout, stderr = proc.communicate()
    return NoAnswer(argv, window, stdout, stderr, verdict, detail)


def run(
    argv: list[str],
    *,
    input=None,
    text: bool = False,
    capture_output: bool = True,
    check: bool = False,
    env: dict[str, str] | None = None,
    cwd: str | Path | None = None,
    window: float = WINDOW_SECONDS,
    max_windows: int = MAX_WINDOWS,
    samples: int = SAMPLES,
    sample_seconds: float = SAMPLE_SECONDS,
    probe: Probe = proc_probe,
    note: Callable[[str], None] = lambda line: print(line, file=sys.stderr, flush=True),
    **popen_kwargs,
) -> subprocess.CompletedProcess:
    """`subprocess.run` whose timeout is judged: raises `NoAnswer` only for a tree that is hung,
    spinning, or starved past `max_windows`.

    Other keywords (`stdout`, `stderr`, `stdin`, `pass_fds`, `start_new_session`, ...) go to
    `subprocess.Popen` and override the defaults `capture_output` and `input` set."""
    pipe = subprocess.PIPE if capture_output else None
    options = {"stdin": subprocess.PIPE if input is not None else None, "stdout": pipe, "stderr": pipe,
               "env": env, "cwd": cwd, "text": text}
    options.update(popen_kwargs)
    proc = subprocess.Popen(argv, **options)
    pending = input
    window_start_cpu = 0.0
    lead = max(0.0, window - samples * sample_seconds)
    detail = ""
    try:
        for index in range(max_windows):
            slices = ([lead] if lead > 0 else []) + [sample_seconds] * samples
            wanting = taken = 0
            cpu_now = window_start_cpu
            for position, slice_seconds in enumerate(slices):
                try:
                    stdout, stderr = proc.communicate(pending, timeout=slice_seconds)
                except subprocess.TimeoutExpired:
                    pending = None
                    if position == 0 and lead > 0:
                        continue
                    cpu_now, runnable = probe(proc.pid)
                    taken += 1
                    wanting += runnable
                    continue
                result = subprocess.CompletedProcess(argv, proc.returncode, stdout, stderr)
                if check:
                    result.check_returncode()
                return result
            used = cpu_now - window_start_cpu
            window_start_cpu = cpu_now
            verdict = judge(used, wanting, taken, window)
            detail = (f"{used:.1f}s of CPU in {window:g}s, a thread runnable in {wanting} of {taken} "
                      f"samples, window {index + 1} of {max_windows}")
            pressure = cpu_pressure()
            if pressure:
                detail += f", {pressure}"
            if verdict != "starved":
                raise _no_answer(proc, argv, window, verdict, detail)
            if index + 1 < max_windows:
                note(f"[starved_or_hung] note: {Path(str(argv[0])).name} starved, not hung "
                     f"({detail}); waiting")
        raise _no_answer(proc, argv, window, "starved",
                         f"runnable but starved for {max_windows} windows of {window:g}s ({detail})")
    finally:
        if proc.poll() is None:
            _kill_tree(proc)
            with contextlib.suppress(Exception):
                proc.communicate()


def selftest() -> list[str]:
    """The verdicts on numbers, then the window loop on real children with a scripted probe."""
    problems: list[str] = []

    def expect(label: str, got: object, want: object) -> None:
        if got != want:
            problems.append(f"starved_or_hung {label}: got {got!r}, want {want!r}")

    # The failed pre-push's case, as it reads when starved: runnable throughout, 2 CPU-s in 30 s.
    expect("runnable, little CPU", judge(2.0, 5, 5, 30), "starved")
    expect("runnable but no CPU at all", judge(0.0, 5, 5, 30), "starved")
    expect("asleep on a lock or a pipe", judge(0.0, 0, 5, 30), "hung")
    expect("runnable in one sample of five", judge(0.1, 1, 5, 30), "hung")
    expect("a loop holding a core", judge(29.0, 5, 5, 30), "spinning")
    expect("no samples", judge(0.0, 0, 0, 30), "hung")

    py = sys.executable
    quick = run([py, "-c", "print('hi')"], text=True, window=2, samples=2, sample_seconds=0.25)
    expect("a quick child answers", (quick.returncode, quick.stdout.strip()), (0, "hi"))
    fed = run([py, "-c", "import sys; print(sys.stdin.read().upper())"], input="abc", text=True,
              window=2, samples=2, sample_seconds=0.25)
    expect("input reaches the child", fed.stdout.strip(), "ABC")
    merged = run([py, "-c", "import sys; print('out'); print('err', file=sys.stderr)"], text=True,
                 stderr=subprocess.STDOUT, start_new_session=True, window=2, samples=2,
                 sample_seconds=0.25)
    expect("Popen keywords reach the child", sorted(merged.stdout.split()), ["err", "out"])

    forever = [py, "-c", "import select; select.select([], [], [])"]

    def scripted(readings: list[tuple[float, bool]]) -> Probe:
        def probe(_pid: int) -> tuple[float, bool]:
            return readings.pop(0) if len(readings) > 1 else readings[0]
        return probe

    def outcome(probe: Probe, max_windows: int, notes: list[str]) -> str:
        try:
            run(forever, window=0.5, max_windows=max_windows, samples=2, sample_seconds=0.1,
                probe=probe, note=notes.append)
        except NoAnswer as exc:
            return exc.verdict
        return "answered"

    notes: list[str] = []
    expect("asleep tree is hung", outcome(scripted([(0.0, False)]), 4, notes), "hung")
    expect("no wait note for a hang", notes, [])
    expect("busy tree is spinning", outcome(scripted([(0.1, True), (5.0, True)]), 4, notes), "spinning")
    starved_notes: list[str] = []
    expect("starved past its windows is starved, not hung",
           outcome(scripted([(0.01, True)]), 3, starved_notes), "starved")
    expect("each extra starved window is noted", len(starved_notes), 2)
    expect("the note says starved", all("starved, not hung" in n for n in starved_notes), True)
    # Starved for a few windows, then it answers: no raise.
    slow = [py, "-c", "import select; select.select([], [], [], 1.2); print('late')"]
    waited: list[str] = []
    late = run(slow, text=True, window=0.5, max_windows=40, samples=2, sample_seconds=0.1,
               probe=scripted([(0.0, True)]), note=waited.append)
    expect("a starved child that answers late passes", late.stdout.strip(), "late")
    expect("its starved windows were noted", bool(waited), True)
    real_cpu, real_runnable = proc_probe(os.getpid())
    expect("the real probe reads this process", (real_cpu > 0, isinstance(real_runnable, bool)), (True, True))
    return problems


if __name__ == "__main__":
    found = selftest()
    for line in found:
        print(f"FAIL {line}")
    print(f"starved_or_hung selftest: {len(found)} failure(s)")
    raise SystemExit(1 if found else 0)
