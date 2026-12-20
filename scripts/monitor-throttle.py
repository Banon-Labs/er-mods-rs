#!/usr/bin/env python3
"""Rate-limit a Monitor event stream to at most one notification per window.

Every stdout line a `Monitor` command emits becomes a conversation message. A
`tail -f | grep` over a live game log has no natural rate: on run
br-20260912-202348-248f one power-of-two-backed-off log line still produced a
notification every few seconds for minutes, and the user had to interrupt the
session three times to stop it. The harness's own suppression only kicks in
after the flood has already been delivered.

This filter sits at the end of such a pipeline and emits at most one line per
`--interval` seconds. Lines arriving inside a closed window are counted, not
dropped silently: the next emitted line carries `[+N suppressed in the last Ms]`
so nothing is lost about volume, and the last suppressed line is the one shown,
because for a progress stream the newest line is the informative one.

The window is wall-clock and starts closed-open: the first line of a stream is
always emitted immediately, so a monitor that fires once and exits is unaffected.

A line held in a closed window is emitted when that window ends, whether or not
another line arrives. Until 2026-12-02 it waited for the next line or for the
end of the stream, and a `tail -F` stream never ends: a status file's `started`
line opened the window, the `exit=0` line a few seconds later was held, and no
line ever followed it (reproduced against scratch status files that day).

Usage, as the final stage of a Monitor command:

    tail -n +1 -F some.log | command grep -E --line-buffered "PATTERN" \
        | python3 scripts/monitor-throttle.py 10

`command grep`, not `grep`: in the Claude Code tool shell `grep` is a function
that runs the embedded ugrep 7.8.4, which holds every match of a pattern like
`^exit=|X ` until its input ends, `--line-buffered` or not (measured
2026-12-02, Monitor bn1jd6ugq, which delivered nothing in 30 minutes).
`.cupcake/policies/claude/monitor_rate_limit.rego` refuses a bare grep stage.

`--selftest` runs the behaviour checks; they need no input.
"""

from __future__ import annotations

import argparse
import os
import select
import subprocess
import sys
import time

#: Below this, a stream is fast enough to flood the conversation, so the guard
#: in `.cupcake/policies/claude/monitor_rate_limit.rego` refuses it. Kept here
#: as well so a direct run reports the same number the policy enforces.
MIN_INTERVAL_SECONDS = 10.0


class Throttle:
    """At most one emitted line per `interval` seconds, driven by the caller's clock.

    `feed` takes a line as it arrives, `tick` is called when no line has arrived by
    `deadline()`, and `finish` at the end of the stream. Split out from `main` so
    `--selftest` can drive it with a fake clock and a list sink.
    """

    def __init__(self, interval: float, emit) -> None:
        self.interval = interval
        self.emit = emit
        self.window_start: float | None = None
        self.suppressed = 0
        self.pending: str | None = None

    def deadline(self) -> float | None:
        """When the held line is due, or None when nothing is held."""
        if self.pending is None or self.window_start is None:
            return None
        return self.window_start + self.interval

    def _emit_pending(self, stamp: float | None) -> None:
        # The count excludes `pending` itself: it is the line being shown, and counting it as
        # suppressed would report one loss that did not happen.
        lost = self.suppressed - 1
        line = self.pending
        self.pending = None
        self.suppressed = 0
        if stamp is not None:
            self.window_start = stamp
        self.emit(f"{line}  [+{lost} suppressed in the last {self.interval:g}s]" if lost > 0 else line)

    def feed(self, line: str, stamp: float) -> None:
        if self.window_start is not None and stamp - self.window_start < self.interval:
            self.suppressed += 1
            self.pending = line
            return
        self.window_start = stamp
        if self.suppressed:
            # Only reachable when the caller did not tick at the deadline; the raw count is right,
            # because every held line is lost and a different line opens the new window.
            self.emit(f"{line}  [+{self.suppressed} suppressed in the last {self.interval:g}s]")
            self.suppressed = 0
            self.pending = None
        else:
            self.emit(line)

    def tick(self, stamp: float) -> None:
        """The window has ended with a line held: emit it now, and open a window from here."""
        due = self.deadline()
        if due is not None and stamp >= due:
            self._emit_pending(stamp)

    def finish(self) -> None:
        """The stream ended: a held line is still owed, since on a run log it says how it ended."""
        if self.pending is not None:
            self._emit_pending(None)


def drive(script, interval: float) -> list[str]:
    """Run a `Throttle` over `script`, a list of (time, line) where line None is a timer wake-up
    at that time, the way `run_stream` calls it; a final `finish`. Returns what it emitted."""
    out: list[str] = []
    t = Throttle(interval, out.append)
    for stamp, line in script:
        t.tick(stamp)
        if line is not None:
            t.feed(line, stamp)
    t.finish()
    return out


def run_stream(fd: int, interval: float, emit, now=time.monotonic) -> None:
    """Read lines from `fd` as they arrive and emit them through a `Throttle`, waking at each held
    line's deadline even when no further input comes."""
    t = Throttle(interval, emit)
    buf = b""
    while True:
        due = t.deadline()
        timeout = None if due is None else max(0.0, due - now())
        ready, _, _ = select.select([fd], [], [], timeout)
        if not ready:
            t.tick(now())
            continue
        chunk = os.read(fd, 65536)
        if not chunk:
            break
        buf += chunk
        *lines, buf = buf.split(b"\n")
        for raw in lines:
            stamp = now()
            t.tick(stamp)
            t.feed(raw.decode("utf-8", "replace"), stamp)
    if buf:
        t.feed(buf.decode("utf-8", "replace"), now())
    t.finish()


def selftest() -> int:
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r} want {want!r}")

    # A burst inside one window: the newest held line goes out when the window ends, with the count
    # of the ones it stands for; a line after a quiet spell goes straight out.
    check(
        "coalesces a burst and reports the count",
        drive([(0, "a"), (1, "b"), (2, "c"), (3, "d"), (10, None), (30, "e"), (31, "f")], 10.0),
        ["a", "d  [+2 suppressed in the last 10s]", "e", "f"],
    )

    check("a single line passes straight through", drive([(5, "only")], 10.0), ["only"])

    # A stream that ends inside a closed window still emits its last line.
    check(
        "the final suppressed line is not lost",
        drive([(0, "x"), (1, "y"), (2, "z")], 10.0),
        ["x", "z  [+1 suppressed in the last 10s]"],
    )

    check("an empty stream emits nothing", drive([], 10.0), [])

    # The bn1jd6ugq shape: `started`, then `exit=0` 4 s later, then nothing, ever (tail -F). The
    # exit line goes out when the window ends, not when a line that never comes arrives.
    check(
        "a held last line goes out when its window ends, with no further input",
        drive([(0, "started 13:32:55"), (4, "exit=0 13:32:59"), (10, None)], 10.0)[:2],
        ["started 13:32:55", "exit=0 13:32:59"],
    )

    # `run_stream` over a real pipe held open, on a fake clock: the held line must go out from the
    # select timeout, while the writer is still open.
    stream = stream_wake_check()
    if stream:
        failures.append(stream)

    # The same through this script as a Monitor runs it, a real pipe the test holds open.
    live = live_pipe_check()
    if live:
        failures.append(live)

    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    if failures:
        return 1
    print("monitor-throttle selftest: 7 checks passed")
    return 0


#: How long a pipe check waits before it calls the throttle hung. Not a latency bound: a correct
#: throttle answers in microseconds of CPU (the end-to-end check also waits out its 10 s window),
#: and the only failure this catches is a held line that never goes out, which waits forever. Under
#: check.sh the selftest runs at SCHED_IDLE (scripts/lib/cpu-courtesy.sh) beside other suites and
#: DLL builds, where seconds pass between a wake-up and the CPU to act on it; the 13 s budget this
#: replaced asserted the window plus 3 s of scheduling and failed there.
HANG_SECONDS = 120.0


def stream_wake_check() -> str:
    """Feed `run_stream` `started` and `exit=0` through a real pipe that stays open, on a fake
    clock. `started` opens the window at 0; the clock then reads 9, so `exit=0` is held with a
    deadline of 10, and every later read adds 0.5 s. The pipe stays open and empty, so only the
    select timing out and `tick` can emit `exit=0` (after about 0.5 s of real time); the outcome
    depends on the order of the clock reads, never on how fast they come. The pipe is closed only
    after `exit=0` is emitted, so a held line released by end-of-stream instead fails. Returns ""
    or the failure."""
    import threading

    read_fd, write_fd = os.pipe()
    clock = [0.0]
    stepping = [False]
    out: list[tuple[str, bool]] = []
    write_open = [True]

    def now() -> float:
        stamp = clock[0]
        if stepping[0]:
            clock[0] += 0.5
        return stamp

    def emit(line: str) -> None:
        out.append((line, write_open[0]))
        if line == "started":
            clock[0] = 9.0
            stepping[0] = True
        elif write_open[0]:
            write_open[0] = False
            os.close(write_fd)

    os.write(write_fd, b"started\nexit=0\n")
    worker = threading.Thread(target=run_stream, args=(read_fd, 10.0, emit, now), daemon=True)
    worker.start()
    worker.join(HANG_SECONDS)
    hung = worker.is_alive()
    if write_open[0]:
        write_open[0] = False
        os.close(write_fd)
    if not hung:
        os.close(read_fd)
    want = [("started", True), ("exit=0", True)]
    if hung or out != want:
        return (f"run_stream, pipe held open: got {out!r} (line, pipe still open)"
                f"{' and it never returned' if hung else ''}, want {want!r}")
    return ""


def live_pipe_check() -> str:
    """Run this script with a 10 s window on a pipe the test writes `started` and `exit=0` into and
    holds open. Returns "" when both lines arrive while the pipe is still open, else what went wrong.
    Timing is not judged: the pipe is closed only after `exit=0` arrives, or after HANG_SECONDS."""
    read_fd, write_fd = os.pipe()
    proc = subprocess.Popen(
        [sys.executable, os.path.abspath(__file__), "10"], stdin=read_fd,
        stdout=subprocess.PIPE, text=True,
    )
    os.close(read_fd)
    os.write(write_fd, b"started\nexit=0\n")
    start = time.monotonic()
    got: list[tuple[float, str]] = []
    write_open = True
    try:
        # One line per readline: the child writes and flushes each line on its own, 10 s apart.
        while len(got) < 2:
            left = HANG_SECONDS - (time.monotonic() - start)
            if left <= 0 or not select.select([proc.stdout], [], [], left)[0]:
                break
            line = proc.stdout.readline()
            if not line:
                break
            got.append((round(time.monotonic() - start, 1), line.rstrip("\n")))
        os.close(write_fd)
        write_open = False
        if len(got) < 2:
            # What the child says once the stream ends tells a held-forever line from a dead child.
            tail = proc.stdout.read()
            got.extend((round(time.monotonic() - start, 1), f"after close: {l}")
                       for l in tail.splitlines())
    finally:
        if write_open:
            os.close(write_fd)
        proc.kill()
        proc.wait()
    lines = [line for _, line in got]
    print(f"live pipe, writer held open: {got}")
    if lines != ["started", "exit=0"]:
        return (f"live pipe held open: got {got!r}, want started then exit=0 while the pipe is "
                f"open (gave up after {HANG_SECONDS:g} s)")
    return ""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "interval",
        nargs="?",
        type=float,
        default=MIN_INTERVAL_SECONDS,
        help=f"seconds between emitted lines (default and minimum {MIN_INTERVAL_SECONDS:g})",
    )
    parser.add_argument("--selftest", action="store_true", help="run the behaviour checks and exit")
    args = parser.parse_args()
    if args.selftest:
        return selftest()
    if args.interval < MIN_INTERVAL_SECONDS:
        print(
            f"monitor-throttle: refusing interval {args.interval:g}s; the minimum is "
            f"{MIN_INTERVAL_SECONDS:g}s, which is what the Monitor guard enforces",
            file=sys.stderr,
        )
        return 2

    def emit(line: str) -> None:
        sys.stdout.write(line + "\n")
        sys.stdout.flush()

    try:
        run_stream(sys.stdin.fileno(), args.interval, emit)
    except BrokenPipeError:
        return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
