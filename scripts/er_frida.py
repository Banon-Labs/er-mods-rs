"""Shared Frida attach for the live-game drivers: the Wine-side server, the game, one script.

Every driver here talks to Elden Ring through the `frida-server.exe` that `scripts/er-frida-up.py`
starts inside the game's own prefix, never through a Linux-side `frida.attach()` (which injects a
Linux bootstrapper into a Windows process and kills it). Forty-odd
drivers each carried their own copy of the same five lines -- add the remote device, enumerate,
find `eldenring.exe`, attach, create a script -- and only `er-frida-watch.py`'s copy was bounded.
This module is that copy, so every driver gets the bound:

* `enumerate_processes` against a server whose wineserver is gone never returns. `find_game_bounded`
  runs it on a daemon thread and raises `TimeoutError` after `timeout_seconds`, which turns a silent
  four-minute hang into an error the caller can report.
* The endpoint is `ER_FRIDA_ENDPOINT` when set, else `127.0.0.1:27042`, the port er-frida-up uses.

`er-frida-watch.py` re-exports `device`, `find_game`, `find_game_bounded`, `find_pid_bounded`,
`EVIDENCE_SCRIPT` and `evidence_module` for the scripts that path-load it. `import frida` happens inside the functions, so importing this
module needs no Frida.

    import er_frida
    dev, session, pid = er_frida.attach_game()          # raises er_frida.GameNotFound
    script, events = er_frida.load_script(session, source)
    payload = er_frida.next_payload(events, seconds)    # None when the window ends quietly
"""

from __future__ import annotations

import os
import pathlib
import queue
import threading

import er_sibling  # this file's own directory: whoever imports er_frida has it on sys.path

PORT = 27042
DEFAULT_ENDPOINT = os.environ.get("ER_FRIDA_ENDPOINT", f"127.0.0.1:{PORT}")
GAME_NAME = "eldenring.exe"
# How long one `enumerate_processes` may take before the server counts as wedged.
ENUMERATE_TIMEOUT_SECONDS = 6.0
# The upper bound on any single blocked wait for an agent message, as on every other wait here.
MESSAGE_WAIT_SECONDS = 30.0
EVIDENCE_SCRIPT = pathlib.Path(__file__).resolve().parent / "er-frida-evidence.py"


class GameNotFound(RuntimeError):
    """The server answered and lists no `eldenring.exe`."""


def device(endpoint: str | None = None):
    """The Wine-side frida server at `endpoint` (default `DEFAULT_ENDPOINT`)."""
    import frida

    return frida.get_device_manager().add_remote_device(endpoint or DEFAULT_ENDPOINT)


def find_game(dev, name: str = GAME_NAME):
    """The Windows pid of the process named `name` (case-insensitive), or None."""
    for process in dev.enumerate_processes():
        if process.name.lower() == name:
            return process.pid
    return None


def _bounded(ask, timeout_seconds: float):
    """`ask()` on a daemon thread, abandoned after `timeout_seconds` with a `TimeoutError`."""
    result: list = []

    def run() -> None:
        try:
            result.append(ask())
        except Exception as exc:  # noqa: BLE001 -- re-raised on the caller's thread below
            result.append(exc)

    worker = threading.Thread(target=run, daemon=True)
    worker.start()
    worker.join(timeout_seconds)
    if not result:
        raise TimeoutError("enumerate_processes did not answer")
    if isinstance(result[0], Exception):
        raise result[0]
    return result[0]


def enumerate_bounded(dev, timeout_seconds: float = ENUMERATE_TIMEOUT_SECONDS):
    """`dev.enumerate_processes()`, raising `TimeoutError` when a stale server never answers."""
    return _bounded(dev.enumerate_processes, timeout_seconds)


def find_game_bounded(dev, timeout_seconds: float = ENUMERATE_TIMEOUT_SECONDS, name: str = GAME_NAME):
    """`find_game` with a bound, because the underlying call has none.

    `enumerate_processes` against a server whose wineserver is gone never returns. Running it on a
    daemon thread and abandoning it converts an indefinite hang into a `TimeoutError` the caller can
    report, which is the difference between a watcher that says what is wrong and one that says
    nothing for four minutes.
    """
    return _bounded(lambda: find_game(dev, name), timeout_seconds)


def find_pid_bounded(dev, pid: int, timeout_seconds: float = ENUMERATE_TIMEOUT_SECONDS):
    """The Windows process with `pid`, or None, under the same stale-server bound."""

    def ask():
        for process in dev.enumerate_processes():
            if process.pid == pid:
                return process
        return None

    return _bounded(ask, timeout_seconds)


def attach_game(endpoint: str | None = None, timeout_seconds: float = ENUMERATE_TIMEOUT_SECONDS):
    """`(device, session, windows_pid)` for the game behind the server.

    Raises `GameNotFound` when the server lists no game, and `TimeoutError` when it does not answer.
    """
    dev = device(endpoint)
    pid = find_game_bounded(dev, timeout_seconds)
    if pid is None:
        raise GameNotFound(f"{GAME_NAME} not found through the wine-side frida server")
    return dev, dev.attach(pid), pid


def attach_gadget(endpoint: str | None = None):
    """`(device, session)` for a `frida-gadget.dll` loaded into the game as an me3 native.

    The gadget listens on the same port as the server and names its process `Gadget`. It is the
    only way to be in the process from its first instruction, which a tracer of interfaces fetched
    once at startup needs; anything that attaches mid-session uses `attach_game` instead.
    """
    dev = device(endpoint)
    return dev, _attach_gadget_with(dev)


def _attach_gadget_with(dev):
    return dev.attach("Gadget")


def attach(endpoint: str | None = None, gadget: str | None = None):
    """`(device, session)` through the gadget at `gadget` when one is named, else the server's game."""
    if gadget:
        return attach_gadget(gadget)
    dev, session, _pid = attach_game(endpoint)
    return dev, session


def load_script(session, source: str, on_message=None):
    """Create and load `source` in `session`. Returns `(script, events)`.

    `events` is a queue of every `send()` payload, unless `on_message` is given, in which case that
    handler receives Frida's raw `(message, data)` and `events` stays empty.
    """
    events: queue.Queue = queue.Queue()
    script = session.create_script(source)
    if on_message is None:
        script.on("message", lambda message, _data: events.put(message["payload"])
                  if message.get("type") == "send" else None)
    else:
        script.on("message", on_message)
    script.load()
    return script, events


def next_payload(events: queue.Queue, seconds: float):
    """The next payload within `seconds` (each blocked wait at most MESSAGE_WAIT_SECONDS), or None."""
    try:
        return events.get(timeout=max(0.0, min(seconds, MESSAGE_WAIT_SECONDS)))
    except queue.Empty:
        return None


def drain(events: queue.Queue) -> list:
    """Every payload already queued, without waiting."""
    out = []
    while True:
        try:
            out.append(events.get_nowait())
        except queue.Empty:
            return out


def evidence_module():
    """`scripts/er-frida-evidence.py`, loaded by path (its name carries a hyphen).

    A fresh copy on every call, read from `EVIDENCE_SCRIPT` as it is at that moment: a test points
    that at a missing file to break the recorder (`test-frida-evidence-wiring.py`).
    """
    return er_sibling.load(str(EVIDENCE_SCRIPT), name="er_frida_evidence", fresh=True)


def selftest() -> int:
    """The helpers against a stand-in device and session; no Frida, no server, no game."""
    import time

    failures: list[str] = []

    def check(label: str, ok: bool) -> None:
        print(("  ok   " if ok else "  FAIL ") + label)
        if not ok:
            failures.append(label)

    class Process:
        def __init__(self, pid: int, name: str):
            self.pid, self.name = pid, name

    class Device:
        def __init__(self, processes, hang=False):
            self.processes, self.hang, self.attached = processes, hang, None

        def enumerate_processes(self):
            if self.hang:
                threading.Event().wait(60)
            return self.processes

        def attach(self, pid):
            self.attached = pid
            return Session()

    class Script:
        def __init__(self, source):
            self.source, self.handler, self.loaded = source, None, False

        def on(self, _signal, handler):
            self.handler = handler

        def load(self):
            self.loaded = True

    class Session:
        def create_script(self, source):
            return Script(source)

    dev = Device([Process(4, "explorer.exe"), Process(77, "EldenRing.exe")])
    check("find_game matches the name case-insensitively", find_game(dev) == 77)
    check("find_game answers None without a game", find_game(Device([Process(4, "x.exe")])) is None)
    check("find_game_bounded returns the pid", find_game_bounded(dev) == 77)
    check("find_pid_bounded finds a process by pid", find_pid_bounded(dev, 4).name == "explorer.exe")
    check("enumerate_bounded returns the process list", len(enumerate_bounded(dev)) == 2)
    gadget_dev = Device([])
    gadget_dev.attach = lambda target: target  # the stand-in session is the target it was given
    check("attach_gadget attaches to the process named Gadget",
          _attach_gadget_with(gadget_dev) == "Gadget")
    started = time.monotonic()
    try:
        find_game_bounded(Device([], hang=True), timeout_seconds=0.2)
        check("a wedged server raises TimeoutError", False)
    except TimeoutError:
        check("a wedged server raises TimeoutError", time.monotonic() - started < 2.0)

    session = Session()
    script, events = load_script(session, "send(1)")
    script.handler({"type": "send", "payload": {"kind": "x"}}, None)
    script.handler({"type": "error", "description": "boom"}, None)
    check("load_script loads and queues only send payloads",
          script.loaded and drain(events) == [{"kind": "x"}])
    seen = []
    script, events = load_script(session, "", on_message=lambda m, d: seen.append(m))
    script.handler({"type": "log"}, None)
    check("a caller's own handler gets every raw message", seen == [{"type": "log"}] and drain(events) == [])
    q: queue.Queue = queue.Queue()
    q.put("a")
    check("next_payload returns a queued payload", next_payload(q, 1.0) == "a")
    check("next_payload returns None when the window ends", next_payload(q, 0.05) is None)
    check("the evidence module loads", hasattr(evidence_module(), "__file__"))
    check("the endpoint defaults to the er-frida-up port",
          os.environ.get("ER_FRIDA_ENDPOINT") is not None or DEFAULT_ENDPOINT == "127.0.0.1:27042")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    import sys

    sys.exit(selftest() if sys.argv[1:] == ["--selftest"] else 2)
