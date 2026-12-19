#!/usr/bin/env python3
"""Show a running `git push` in a new kitty split, and close the split 5 seconds after it ends.

User request 2026-10-19: "tail pushes in a new kitty tab until they complete, where terminal will
exit after a 5 second delay". A push here runs the pre-push hook's whole check suite, ten minutes
or more, and the agent runs it as a background task whose output only the agent could see. Since
2026-11-07 ("Can we do kitty split instead of tab by default?") the window is a split in the
agent session's own tab; `--tab` opens a new tab as before.

    python3 scripts/kitty-tail-push.py --log <the background task's output file>
    python3 scripts/kitty-tail-push.py --log <file> --pid <git push pid>
    python3 scripts/kitty-tail-push.py --verdict <file>     # what the window prints at the end
    python3 scripts/kitty-tail-push.py --log <file> --monitor-command   # the Monitor to arm, only
    python3 scripts/kitty-tail-push.py --selftest

After opening the window it also prints the Monitor command that wakes the agent on a red stage
(`tail -n +1 --pid=<pid> -F <log> | command grep --line-buffered -E <filter> | python3
.../monitor-throttle.py 10`; `command grep`, because the tool shell's bare `grep` is an embedded
ugrep that holds the filter's matches until the push ends): the split is the user's view and wakes nobody. The filter is
`MONITOR_FILTER` in scripts/cupcake_red_stage_watch.py, defined there once. See `monitor_command`
below.

Without `--pid`, the push followed is the one writing `--log`: the process holding the log open
for writing (scripts/kitty-tail-task.py's `writers`, over `/proc/<pid>/fd`), or, when that is the
task's wrapping shell, the `git ... push` in its process tree (a writer with none is followed
itself). It never picks a push by recency: with several pushes running, the newest one is some
other log's. A log no live process writes is a push that has ended, and the window shows it whole
and closes. A `--log` that does not exist is refused: a wrong path has no writer either, and it
used to be resolved to the newest push (four logs passed from zsh as `$T/$1.output`, where `$1`
held "<task id> <label>" because zsh does not split `$p`, all got the fourth push's pid). The
window runs `tail --pid`, so it follows the
log exactly as long as that process lives -- the end of the push is the event, not a timer. It
then prints `PUSH SUCCEEDED` or `PUSH FAILED` from git's own output, waits the 5 seconds the user
asked for so the verdict can be read, and exits, which closes the window (and a tab with it).

kitty is reached through `$KITTY_LISTEN_ON`, and the split placed, as in
scripts/kitty-user-command.py: kitty.conf listens on a random port.
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import re
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

CLOSE_DELAY_SECONDS = 5


def _kuc():
    """scripts/kitty-user-command.py, for the split-or-tab placement every kitty helper shares."""
    spec = importlib.util.spec_from_file_location(
        "kitty_user_command", Path(__file__).resolve().parent / "kitty-user-command.py"
    )
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod

# git's summary line for a ref it updated: ` * [new branch]  a -> a`, or `   1a2b3c4..5d6e7f8  a -> a`.
# A fast-forward or a new branch is the only shape a push here can take: force is guard-denied.
UPDATED_REF = re.compile(r"^ (\* \[new branch\]|  [0-9a-f]{7,}\.\.[0-9a-f]{7,}) ", re.MULTILINE)
REJECTED = re.compile(r"^error: failed to push|^ ! \[", re.MULTILINE)


def verdict(text: str) -> str:
    if UPDATED_REF.search(text) and not REJECTED.search(text):
        return "PUSH SUCCEEDED"
    return "PUSH FAILED"


def is_git_push(pid: int, proc: Path = Path("/proc")) -> bool:
    """Whether `pid` runs `git ... push`."""
    try:
        argv = (proc / str(pid) / "cmdline").read_bytes().split(b"\0")
    except OSError:
        return False
    words = [Path(a.decode(errors="replace")).name for a in argv if a]
    return bool(words) and words[0] == "git" and "push" in words[1:]


def newest_push_pid() -> int | None:
    """The most recently started `git ... push` process this user owns, or None. Only the selftest
    uses it, to show its concurrent pushes would catch a lookup that picked by recency."""
    uid = os.getuid()
    best: tuple[int, int] | None = None
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            if entry.stat().st_uid != uid:
                continue
            started = int((entry / "stat").read_text().rsplit(")", 1)[1].split()[19])
        except (OSError, ValueError, IndexError):
            continue
        if not is_git_push(int(entry.name)):
            continue
        # Start times count clock ticks, so two pushes can share one; the higher pid is the later.
        if best is None or (started, int(entry.name)) > best:
            best = (started, int(entry.name))
    return best[1] if best else None


def _tail_task():
    """scripts/kitty-tail-task.py, for its writer lookup (`writers`, `wait_for_writers`)."""
    spec = importlib.util.spec_from_file_location(
        "kitty_tail_task", Path(__file__).resolve().parent / "kitty-tail-task.py"
    )
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def push_in_tree(writer: int, proc: Path = Path("/proc")) -> int | None:
    """The `git ... push` process belonging to `writer`, a process holding the log open for
    writing: the writer itself, else the topmost git push below it (the background task's shell
    is usually the writer and git its child), else its nearest ancestor that is a git push."""
    tt = _tail_task()
    if is_git_push(writer, proc):
        return writer
    below = []
    for entry in proc.iterdir():
        if entry.name.isdigit() and is_git_push(int(entry.name), proc) \
                and writer in tt._ancestors(int(entry.name), proc):
            below.append(int(entry.name))
    top = [p for p in below if tt._ancestors(p, proc).isdisjoint(below)]
    if top:
        return min(top)
    p = tt._parent(writer, proc)
    while p and p > 1:
        if is_git_push(p, proc):
            return p
        p = tt._parent(p, proc)
    return None


def push_pid_for_log(log: Path, wait: float | None = None) -> tuple[int | None, str]:
    """The git push writing `log`, and how it was found. Several pushes can run at once, and the
    newest one is not necessarily this log's (measured: logs bv25z7362 and bgllvby3m, written by
    pushes 704618 and 705071, both got 705071). A writer with no git push in its tree is followed
    itself. A log nobody writes gives None: its push has ended. A log that does not exist is
    refused (SystemExit): nothing writes it, so any pid chosen for it would be a guess."""
    if not log.exists():
        raise SystemExit(f"--log {str(log)!r} does not exist, so no process writes it; pass the push "
                         f"task's output file exactly (a space in the path is a sign the shell did "
                         f"not split a variable)")
    tt = _tail_task()
    found = tt.wait_for_writers(str(log)) if wait is None else tt.wait_for_writers(str(log), wait)
    for writer in found:
        pid = push_in_tree(writer)
        if pid:
            return pid, f"the git push writing {log}"
    if found:
        # The log's own writer ends with its task; an unrelated push does not.
        return found[0], f"the writer of {log}, which has no git push in its process tree"
    return None, f"no live process holds {log} open for writing: its push has ended"


# The window paints the log as it reads it (user, 2026-10-19). A push's output goes to a file, so
# neither git nor check.sh colors it, and check.sh writes its stage verdicts as plain words even
# on a terminal. Painting in the viewer covers every producer at once. Order matters: a line that is red is red even if it also
# says "ok" somewhere.
RED_RE = re.compile(
    r"\bRED\b|\bFAIL(?:ED|URE)?\b|\bREFUS(?:ED|ING)\b|\berror\b|\[rejected\]|PUSH FAILED|Traceback"
)
YELLOW_RE = re.compile(r"\bSKIPPED\b|\bINCONCLUSIVE\b|\bNOT RUN\b|\bwarning\b")
GREEN_RE = re.compile(r"\bgreen\b|\bPASS(?:ED)?\b|\bpassed\b|^\s*ok\b|\bOK\b|PUSH SUCCEEDED|\[new branch\]|\.\.[0-9a-f]{7,}\s")
PAINT = {"red": "\033[31m", "yellow": "\033[33m", "green": "\033[32m"}
BOLD, RESET = "\033[1m", "\033[0m"


def paint(line: str) -> str:
    """One log line with the colour its verdict words call for; stage lines are also bold."""
    colour = next(
        (PAINT[name] for name, rx in (("red", RED_RE), ("yellow", YELLOW_RE), ("green", GREEN_RE)) if rx.search(line)),
        "",
    )
    bold = BOLD if line.startswith(">>> ") else ""
    return f"{bold}{colour}{line}{RESET}" if colour or bold else line


def tab_script(log: Path, pid: int | None) -> str:
    me = shlex.quote(str(Path(__file__).resolve()))
    quoted = shlex.quote(str(log))
    follow = f"tail -n +1 --pid={pid} -f {quoted}" if pid else f"cat {quoted}"
    return "\n".join(
        [
            f"{follow} | python3 -u {me} --paint",
            "echo",
            f"python3 {me} --verdict {quoted} | python3 -u {me} --paint",
            f"echo 'closing in {CLOSE_DELAY_SECONDS}s'",
            # The delay the user asked for, so the verdict stays on screen long enough to read.
            f"sleep {CLOSE_DELAY_SECONDS}",
        ]
    )


def launch_argv(log: Path, pid: int | None, title: str, focus: bool, kind: str) -> tuple[list[str], str]:
    """The `kitty @ launch` arguments after `--to`, and where the window lands in words."""
    where_argv, where = _kuc().placement(kind, title)
    argv = ["launch", *where_argv]
    if not focus:
        argv.append("--keep-focus")
    return [*argv, "bash", "-c", tab_script(log, pid)], where


def open_window(log: Path, pid: int | None, title: str, focus: bool, kind: str) -> int:
    listener = os.environ.get("KITTY_LISTEN_ON", "").strip()
    if not listener:
        print(
            "KITTY_LISTEN_ON is not set, so there is no kitty to talk to; run this from a shell kitty started.",
            file=sys.stderr,
        )
        return 2
    launch, where = launch_argv(log, pid, title, focus, kind)
    argv = ["kitty", "@", "--to", listener, *launch]
    result = subprocess.run(argv, capture_output=True, text=True, timeout=20, check=False)
    if result.returncode != 0:
        print(f"kitty @ launch failed ({result.returncode}): {result.stderr.strip()}", file=sys.stderr)
        return 1
    following = f"pid {pid}" if pid else "no live push process; showing the finished log"
    print(
        f"opened kitty {kind} {title!r} (window {result.stdout.strip()}, in {where}), "
        f"following {log} ({following})"
    )
    print(monitor_hint(log, pid))
    return 0


def monitor_command(log: Path, pid: int | None) -> str:
    """The Monitor command that wakes the agent on a red stage of this push (user, 2026-11-25:
    "not wait until all checks pass before addressing any one of the failing reds"). The split
    above is the user's view and wakes nobody. The command is built by
    scripts/cupcake_red_stage_watch.py, the module behind the Stop guard
    `no_unwatched_red_stage.rego` that asks for it, so the two cannot disagree; with the push's
    pid, `tail --pid` ends the Monitor when the push ends."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import cupcake_red_stage_watch as watch

    return watch.monitor_command(str(log), pid)


def monitor_hint(log: Path, pid: int | None) -> str:
    return (
        "arm this Monitor (timeout_ms 1800000) so a red stage wakes you while the other stages "
        f"still run; on a `>>> stage <name> RED` line, read that stage's log and start the fix:\n"
        f"    {monitor_command(log, pid)}"
    )


def selftest() -> int:
    new_branch = "To github.com:Banon-Labs/er-mods-rs.git\n * [new branch]      fix/x -> fix/x\n"
    fast_forward = "To github.com:Banon-Labs/er-mods-rs.git\n   1a2b3c4..5d6e7f8  fix/x -> fix/x\n"
    hook_failed = ">>> stage lint  red\nerror: failed to push some refs to 'github.com:x/y.git'\n"
    rejected = " ! [rejected]        fix/x -> fix/x (fetch first)\nerror: failed to push some refs\n"
    cases = [
        (new_branch, "PUSH SUCCEEDED"),
        (fast_forward, "PUSH SUCCEEDED"),
        (hook_failed, "PUSH FAILED"),
        (rejected, "PUSH FAILED"),
        ("", "PUSH FAILED"),
    ]
    failures = [(text, want, verdict(text)) for text, want in cases if verdict(text) != want]
    for text, want, got in failures:
        print(f"FAIL verdict: wanted {want}, got {got} for {text!r}")
    with tempfile.NamedTemporaryFile("w", suffix=".log") as log:
        for pid in (None, 4242):
            check = subprocess.run(["bash", "-n", "-c", tab_script(Path(log.name), pid)],
                                   capture_output=True, text=True, timeout=10)
            if check.returncode != 0:
                failures.append(("tab script", "parses", check.stderr))
                print(f"FAIL tab script for pid={pid} does not parse: {check.stderr.strip()}")
    painted = [
        (">>> stage product        RED (exit 1)    107s   /run/x/product.log", PAINT["red"]),
        (">>> stage docs           green             2s   /run/x/docs.log", PAINT["green"]),
        ("  FAILED        line 2496  python3 x.py", PAINT["red"]),
        ("  ok    the refusal names the file", PAINT["green"]),
        ("  SKIPPED       line 2206  needs image-1162", PAINT["yellow"]),
        ("PUSH SUCCEEDED", PAINT["green"]),
        ("PUSH FAILED", PAINT["red"]),
    ]
    for line, colour in painted:
        if not paint(line).startswith((colour, BOLD + colour)):
            failures.append(("paint", colour, line))
            print(f"FAIL paint: {line!r} did not get {colour!r}")
    if paint("cache /home/x/r3-boards/abc") != "cache /home/x/r3-boards/abc":
        failures.append(("paint", "plain", "neutral line"))
        print("FAIL paint: a line with no verdict word was coloured")
    script = tab_script(Path("/tmp/a log with spaces.txt"), 7)
    if "'/tmp/a log with spaces.txt'" not in script or "--pid=7" not in script:
        failures.append(("quoting", "quoted", script))
        print(f"FAIL the log path is not quoted or the pid is missing:\n{script}")
    monitor = monitor_command(Path("/tmp/a log.txt"), 7)
    if not monitor.startswith("tail -n +1 --pid=7 -F '/tmp/a log.txt' | command grep --line-buffered -E ") \
            or "RED" not in monitor or not monitor.endswith("/scripts/monitor-throttle.py 10"):
        failures.append(("monitor", "command", monitor))
        print(f"FAIL the Monitor command does not follow the log with --pid through RED and the throttle:\n{monitor}")
    else:
        print(f"ok   monitor command: {monitor}")
    failures += filter_selftest(monitor)
    failures += launch_selftest()
    failures += writer_selftest()
    print("selftest:", "FAIL" if failures else "ok")
    return 1 if failures else 0


def filter_selftest(monitor: str) -> list:
    """The grep stage of the printed Monitor command is the shared filter
    (cupcake_red_stage_watch.MONITOR_FILTER), and the real `grep -E` it runs wakes on a red stage
    and a rustc error but not on `Compiling thiserror` (2026-11-30: the old filter's bare `error`
    woke a session on that crate name during a push's cargo run)."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import cupcake_red_stage_watch as watch

    failures = []
    stage = monitor.split(" | ")[1]
    pattern = shlex.split(stage)[-1]
    if pattern != watch.MONITOR_FILTER:
        failures.append(("filter", "shared", pattern))
        print(f"FAIL the printed filter is not cupcake_red_stage_watch.MONITOR_FILTER: {pattern!r}")
    cases = [
        ("   Compiling thiserror v1.0.69", False),
        ("   Compiling thiserror-impl v1.0.69", False),
        (">>> stage lint           RED (exit 1)    107s   /run/x/lint.log", True),
        ("error[E0425]: cannot find value `x` in this scope", True),
    ]
    for line, want in cases:
        got = subprocess.run(["grep", "-E", "-q", "--", pattern], input=line + "\n", text=True,
                             capture_output=True, timeout=10).returncode == 0
        if got != want:
            failures.append(("filter", line, got))
            print(f"FAIL grep -E with the printed filter {'passes' if got else 'drops'} {line!r}")
        else:
            print(f"ok   grep -E {'passes' if want else 'drops'} {line!r}")
    return failures


def writer_selftest() -> list:
    """Four pushes at once, each a background task's shell writing its own log with a `git ...
    push` child, started one after another: each `--log` resolves to the git push in its own
    writer's tree, never to the newest push, and so does `--monitor-command`. A log nobody writes
    resolves to no pid (the push ended). A `--log` that does not exist -- the space-joined path
    zsh built from `$T/$1.output` when `$1` held "<id> <label>" -- is refused, and
    `--monitor-command` exits non-zero on it instead of printing the newest push's pid."""
    failures = []
    # `exec -a git` names the child `git`, and `push` is in its argv, as for a real push. It says
    # `ready` on stderr once running, then blocks reading stdin: the test waits on that line and
    # ends it by closing stdin. The trailing `:` keeps the shell alive as the parent, as the
    # harness's task shell is.
    fake_push = ("(exec -a git python3 -c 'import sys; print(\"ready\", file=sys.stderr, flush=True);"
                 " sys.stdin.read()' push); :")
    procs = []

    def git_child(shell: int) -> int | None:
        try:
            kids = Path(f"/proc/{shell}/task/{shell}/children").read_text().split()
        except OSError:
            kids = []
        return next((int(k) for k in kids if is_git_push(int(k))), None)

    with tempfile.TemporaryDirectory() as tmp:
        logs = [Path(tmp) / f"{name}.output" for name in "abcd"]
        try:
            gits = []
            for log in logs:
                with open(log, "w") as out:
                    proc = subprocess.Popen(["bash", "-c", fake_push], stdout=out, stdin=subprocess.PIPE,
                                            stderr=subprocess.PIPE, text=True)
                procs.append(proc)
                # Each starts only after the previous git says it runs, so d's is the newest push.
                proc.stderr.readline()
                gits.append(git_child(proc.pid))
            if None in gits:
                failures.append(("writer", "fake push started", gits))
                print(f"FAIL the fake git push children did not start: {gits}")
                return failures
            if newest_push_pid() != gits[-1]:
                failures.append(("writer", "premise", newest_push_pid()))
                print(f"FAIL premise: d's git {gits[-1]} is not the newest push ({newest_push_pid()})")
            resolved = []
            for log, git, shell in zip(logs, gits, procs):
                pid, how = push_pid_for_log(log, wait=2)
                resolved.append(pid)
                if pid != git:
                    failures.append(("writer", str(log), (pid, how)))
                    print(f"FAIL --log {log.name} resolved to {pid} ({how}); its writer {shell.pid}'s git push is {git}")
                else:
                    print(f"ok   --log {log.name}: writer shell {shell.pid} -> its git push {pid}")
            if len(set(resolved)) != len(logs):
                failures.append(("writer", "distinct", resolved))
                print(f"FAIL the {len(logs)} concurrent logs did not map to {len(logs)} distinct pushes: {resolved}")
            else:
                print(f"ok   {len(logs)} concurrent logs map to {len(logs)} distinct pushes {resolved}, "
                      f"newest {gits[-1]} only for {logs[-1].name}")
                got = subprocess.run([sys.executable, __file__, "--monitor-command", "--log", str(log)],
                                     capture_output=True, text=True, timeout=20)
                if f"--pid={git} " not in got.stdout:
                    failures.append(("writer", "monitor", got.stdout))
                    print(f"FAIL --monitor-command --log {log.name} did not follow {git}: {got.stdout.strip()}")
                else:
                    print(f"ok   --monitor-command --log {log.name} follows --pid={git}")
            plain_log = Path(tmp) / "plain.output"
            with open(plain_log, "w") as out:
                procs.append(subprocess.Popen(["bash", "-c", "cat >/dev/null; :"], stdout=out,
                                              stdin=subprocess.PIPE, text=True))
            pid, how = push_pid_for_log(plain_log, wait=2)
            if pid != procs[-1].pid:
                failures.append(("writer", "no push in tree", (pid, how)))
                print(f"FAIL a writer with no git push: {pid} ({how}), wanted the writer {procs[-1].pid}")
            else:
                print(f"ok   a writer with no git push in its tree is followed itself: {pid}")
            quiet = Path(tmp) / "quiet.output"
            quiet.write_text("")
            pid, how = push_pid_for_log(quiet, wait=0)
            if pid is not None:
                failures.append(("writer", "no writer", (pid, how)))
                print(f"FAIL a log nobody writes resolved to pid {pid} ({how}), wanted none")
            else:
                print(f"ok   a log nobody writes gets no pid, with pushes running: {how}")
            # zsh does not split `$p`, so `set -- $p` put "a push-a" in $1 and the path became this.
            joined = Path(tmp) / "a push-a.output"
            try:
                pid, how = push_pid_for_log(joined, wait=0)
                failures.append(("writer", "missing log", (pid, how)))
                print(f"FAIL a --log that does not exist resolved to {pid} ({how})")
            except SystemExit as refused:
                print(f"ok   a --log that does not exist is refused: {refused}")
            got = subprocess.run([sys.executable, __file__, "--monitor-command", "--log", str(joined)],
                                 capture_output=True, text=True, timeout=20)
            if got.returncode == 0 or "--pid=" in got.stdout:
                failures.append(("writer", "missing log cli", (got.returncode, got.stdout)))
                print(f"FAIL --monitor-command on a missing --log exited {got.returncode}: {got.stdout.strip()}")
            else:
                print(f"ok   --monitor-command on a missing --log exits {got.returncode} and prints no pid")
        finally:
            for p in procs:
                try:
                    kids = Path(f"/proc/{p.pid}/task/{p.pid}/children").read_text().split()
                except OSError:
                    kids = []
                for k in kids:
                    try:
                        os.kill(int(k), 15)
                    except OSError:
                        pass
                if p.stdin:
                    p.stdin.close()
                p.terminate()
                p.wait(timeout=5)
    return failures


def launch_selftest() -> list:
    """A split goes in the tab of the window named by `$KITTY_WINDOW_ID`; `--tab` opens a tab;
    `--focus` drops `--keep-focus`."""
    failures = []
    saved = os.environ.get("KITTY_WINDOW_ID")
    os.environ["KITTY_WINDOW_ID"] = "9"
    try:
        log = Path("/tmp/p.log")
        cases = [
            ("split", False, ["launch", "--type=window", "--location=split", "--window-title=push",
                              "--match=window_id:9", "--next-to=id:9", "--keep-focus"]),
            ("split", True, ["launch", "--type=window", "--location=split", "--window-title=push",
                             "--match=window_id:9", "--next-to=id:9"]),
            ("tab", False, ["launch", "--type=tab", "--tab-title=push", "--keep-focus"]),
        ]
        for kind, focus, want in cases:
            argv, where = launch_argv(log, 7, "push", focus, kind)
            got = argv[: argv.index("bash")]
            if got != want or argv[argv.index("bash"):] != ["bash", "-c", tab_script(log, 7)]:
                failures.append(("launch", kind, got))
                print(f"FAIL launch argv for {kind} focus={focus}: {argv[:8]}")
            else:
                print(f"ok   {kind} focus={focus} -> {got[1:]} ({where})")
    finally:
        if saved is None:
            os.environ.pop("KITTY_WINDOW_ID", None)
        else:
            os.environ["KITTY_WINDOW_ID"] = saved
    return failures


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--log", type=Path, help="the push's output file (a background task's output)")
    parser.add_argument("--pid", type=int, help="the git push process; default: the git push writing --log "
                        "(the git push in the tree of the process holding it open for writing, else that "
                        "process); with no writer the push has ended and the log is shown whole")
    parser.add_argument("--title", default="git push", help="the window's title (the tab's with --tab)")
    parser.add_argument("--focus", action="store_true", help="switch to the new window instead of staying put")
    parser.add_argument("--tab", action="store_true", help="open a new tab instead of a split in the agent's own tab")
    parser.add_argument("--verdict", type=Path, metavar="LOG", help="print PUSH SUCCEEDED/FAILED for a log and exit")
    parser.add_argument("--paint", action="store_true", help="colour stdin's verdict words onto stdout (the tab's filter)")
    parser.add_argument("--monitor-command", action="store_true",
                        help="print only the Monitor command for --log (with the push's pid) and open no window")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args(argv)
    if args.selftest:
        return selftest()
    if args.monitor_command:
        if not args.log:
            parser.error("--monitor-command needs --log")
        pid = args.pid
        if pid is None:
            pid, how = push_pid_for_log(args.log)
            print(f"pid {pid}: {how}", file=sys.stderr)
        print(monitor_command(args.log, pid))
        return 0
    if args.paint:
        for line in sys.stdin:
            sys.stdout.write(paint(line.rstrip("\n")) + "\n")
            sys.stdout.flush()
        return 0
    if args.verdict:
        text = args.verdict.read_text(errors="replace") if args.verdict.exists() else ""
        print(verdict(text))
        return 0
    if not args.log:
        parser.error("--log is required")
    kind = "tab" if args.tab else "split"
    pid = args.pid
    if pid is None:
        pid, how = push_pid_for_log(args.log)
        print(f"pid {pid}: {how}")
    return open_window(args.log, pid, args.title, args.focus, kind)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
