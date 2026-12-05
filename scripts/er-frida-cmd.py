#!/usr/bin/env python3
"""Send one command to a command-file Frida agent (geom-lab.js, grass-lab.js) and print its reply.

    er-frida-cmd.py <cmd.json> <agent log .jsonl> '<json command, no seq>' [timeout seconds]
    er-frida-cmd.py --selftest

The agents act once per new `seq`, so this keeps the last seq it used in `<cmd.json>.seq` (starting
at 30000, clear of the hand-written ones), writes the command with the next one, and waits for the
first message in the log after that write whose `kind` is the op's own or `error`. Exits 1 when no
reply arrives within the timeout (default 10 s, capped at 30 s), which means the agent is not
polling. The wait is an inotify watch on the log's directory, never a sleep.

`send()` is the same exchange for other scripts (er-param-csv-apply.py drives param-lab.js with
it); load this file with importlib, since the hyphen rules out `import`.
"""
import json
import os
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_run_lib  # noqa: E402

MAX_TIMEOUT_SECONDS = 30
# First seq used when neither the command file nor its sidecar holds one, clear of hand-written ones.
SEQ_START = 30000


def next_seq(cmdfile: str) -> int:
    """One past the larger of the sidecar's last seq and the command file's own, or SEQ_START."""
    try:
        seq = int(open(cmdfile + ".seq").read()) + 1
    except (OSError, ValueError):
        seq = SEQ_START
    try:
        seq = max(seq, int(json.load(open(cmdfile)).get("seq", 0)) + 1)
    except (OSError, ValueError, AttributeError):
        pass
    return seq


def reply_after(log: str, start: int, kinds: set):
    """The first agent message in the log past byte `start` whose kind is in `kinds`, or None."""
    try:
        handle = open(log, encoding="utf-8")
    except OSError:
        return None
    with handle:
        handle.seek(start)
        for line in handle:
            try:
                payload = json.loads(line)["message"].get("payload")
            except (ValueError, KeyError, AttributeError):
                continue  # the watcher is mid-line; the next write wakes us again
            if isinstance(payload, dict) and payload.get("kind") in kinds:
                return payload
    return None


def send(cmdfile: str, log: str, body: dict, timeout: float):
    """Write `body` with the next seq to `cmdfile` and wait for the agent's reply in `log`.

    The watcher posts the command to the agent when the file changes and appends the agent's
    reply to the log. The wait is an inotify watch on the log's directory, armed before the write
    so a reply that lands at once still raises an event; without inotify, a pidfd wait on this
    process blocks out the remainder on a real descriptor, as er-frida-watch.py does. The reply
    is the first message whose `kind` is the op's own, `error`, or one of `body["expect"]` (a
    `place` inside geom-lab answers `place`, a batch answers per sub-command).

    Returns (seq, reply), the reply None when none arrived within `timeout`.
    """
    seq = next_seq(cmdfile)
    os.makedirs(os.path.dirname(os.path.abspath(cmdfile)), exist_ok=True)
    os.makedirs(os.path.dirname(os.path.abspath(log)), exist_ok=True)
    with open(cmdfile + ".seq", "w") as f:
        f.write(str(seq))
    start = os.path.getsize(log) if os.path.exists(log) else 0
    watch = er_run_lib.DirectoryWatch(Path(log).resolve().parent)
    with open(cmdfile, "w") as f:
        f.write(json.dumps(dict(body, seq=seq)))
    kinds = {body["op"], "error"} | set(body.get("expect", []))
    end = time.monotonic() + timeout
    try:
        while True:
            reply = reply_after(log, start, kinds)
            if reply is not None:
                return seq, reply
            remaining = end - time.monotonic()
            if remaining <= 0:
                return seq, None
            if watch.available:
                watch.wait(remaining)
            else:
                er_run_lib.wait_for_exit(os.getpid(), remaining)
    finally:
        watch.close()


def selftest() -> int:
    """next_seq and reply_after on files, and send() answered by a reply already in the log."""
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        cmd = os.path.join(tmp, "cmd.json")
        log = os.path.join(tmp, "agent.jsonl")
        if next_seq(cmd) != SEQ_START:
            failures.append("next_seq without files is not SEQ_START")
        with open(cmd, "w") as f:
            f.write(json.dumps({"op": "x", "seq": 40000}))
        if next_seq(cmd) != 40001:
            failures.append("next_seq does not pass the command file's own seq")
        with open(cmd + ".seq", "w") as f:
            f.write("50000")
        if next_seq(cmd) != 50001:
            failures.append("next_seq does not pass the sidecar's seq")

        lines = ['{"message": {"payload": {"kind": "place", "n": 1}}}', "half a li",
                 '{"other": 1}', '{"message": {"payload": {"kind": "dump", "rows": []}}}']
        with open(log, "w") as f:
            f.write("\n".join(lines) + "\n")
        if (reply_after(log, 0, {"dump"}) or {}).get("kind") != "dump":
            failures.append("reply_after missed the dump reply")
        if reply_after(log, 0, {"write"}) is not None:
            failures.append("reply_after answered a kind nobody sent")
        if reply_after(os.path.join(tmp, "absent.jsonl"), 0, {"dump"}) is not None:
            failures.append("reply_after on a missing log is not None")

        # A reply written after the mark is found; one before it is not, so the wait times out.
        seq, reply = send(cmd, log, {"op": "dump"}, 0.05)
        if seq != 50001 or reply is not None:
            failures.append(f"send answered from before its own write: {seq} {reply}")
        written = json.load(open(cmd))
        if written != {"op": "dump", "seq": 50001} or open(cmd + ".seq").read() != "50001":
            failures.append(f"send wrote {written}")

        # The agent's side: once the command file carries the new seq, append its reply. Its watch
        # is armed here, before send() writes, so the write cannot slip past it.
        import threading

        agent_watch = er_run_lib.DirectoryWatch(Path(tmp))

        def agent():
            deadline = time.monotonic() + 5
            while (left := deadline - time.monotonic()) > 0:
                try:
                    if json.load(open(cmd)).get("seq") == 50002:
                        break
                except (OSError, ValueError):
                    pass
                if agent_watch.available:
                    agent_watch.wait(left)
                else:
                    er_run_lib.wait_for_exit(os.getpid(), min(left, 0.05))
            with open(log, "a") as f:
                f.write('{"message": {"payload": {"kind": "error", "message": "no such param"}}}\n')

        helper = threading.Thread(target=agent)
        helper.start()
        seq, reply = send(cmd, log, {"op": "write"}, 5)
        helper.join()
        agent_watch.close()
        if seq != 50002 or (reply or {}).get("message") != "no such param":
            failures.append(f"send missed the reply written after its command: {seq} {reply}")
    for f in failures:
        print(f"FAIL {f}")
    print("selftest: " + ("FAILED" if failures else "ok"))
    return 1 if failures else 0


def main():
    if sys.argv[1:] == ["--selftest"]:
        return selftest()
    if len(sys.argv) < 4:
        print(__doc__)
        return 2
    cmdfile, log, body = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
    timeout = min(float(sys.argv[4]) if len(sys.argv) > 4 else 10, MAX_TIMEOUT_SECONDS)
    seq, reply = send(cmdfile, log, body, timeout)
    if reply is not None:
        print(json.dumps(reply)[: int(os.environ.get("MAXC", "8000"))])
        return 0
    print(f"no reply in {timeout}s (seq {seq})")
    return 1


if __name__ == "__main__":
    sys.exit(main())
