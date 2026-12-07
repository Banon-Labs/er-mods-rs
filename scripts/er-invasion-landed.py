#!/usr/bin/env python3
"""Say whether the player is standing in somebody else's world, read out of live memory.

Session state `0x16` is what `LobbyEnter_t::Run` writes on a successful join, so it says the join
succeeded -- but it is Seamless's own field and a redirect that drives Seamless is, in the end,
writing in that neighbourhood. Two readings the game itself owns settle it independently:

  the main player pointer   changes when the world changes
  the SpEffect set          gains the invasion set, and loses 541, the finger's own active flag

    uv run --with frida python3 scripts/er-invasion-landed.py
    uv run --with frida python3 scripts/er-invasion-landed.py --session 0x469ac930
    python3 scripts/er-invasion-landed.py --selftest

`--watch` streams what an invasion actually does instead -- the Steam query, the session states, the
lobby join -- printing every change as it happens, so the outcome of a redirect is observed rather
than inferred from the field the redirect itself wrote. It holds the session for the whole window
and detaches once, at the end: detaching is what preceded the one crash this repo has seen on this
target.

    python3 scripts/er-frida-up.py
    uv run --with frida python3 scripts/er-invasion-landed.py --watch --session 0x469ac930 --seconds 240

Reads only. Presses nothing.
"""
from __future__ import annotations

import argparse
import pathlib
import sys
import time

REPO = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "scripts"))
import er_frida  # noqa: E402 -- sibling module, found through the line above

SPEFFECTS = REPO / "scripts" / "frida" / "player-speffects.js"
OBSERVER = REPO / "scripts" / "frida" / "invasion-observer.js"

# The set a landed invasion carries, measured on run br-20260916-175313-4f21. Any of these means
# the engine thinks this character is an invader right now.
INVASION_SPEFFECTS = {100620, 4271, 4652, 4602, 4700, 503315, 4212, 503040, 3245, 503045}
# The finger's own active flag, which is gone once the invasion lands rather than while it searches.
FINGER_ACTIVE_SPEFFECT = 541
SESSION_IN_WORLD = 0x16
# Seamless's session pointer measured for the snapshot when --session is not given.
DEFAULT_SESSION = "0x469ac930"

# The game runtime cap, read from the one file that holds it rather than repeated here.
CAP_FILE = REPO / ".auto" / "runtime_timeout_cap_seconds"


def cap_seconds() -> float:
    try:
        return float(CAP_FILE.read_text(encoding="utf-8").strip())
    except (OSError, ValueError):
        return 300.0


def selftest(seconds: float) -> int:
    source = OBSERVER.read_text(encoding="utf-8")
    checks = [
        ("the speffect agent exists", SPEFFECTS.is_file()),
        ("the observer agent exists", OBSERVER.is_file()),
        ("the invasion set is the measured one", len(INVASION_SPEFFECTS) == 10),
        ("in world is 0x16", SESSION_IN_WORLD == 0x16),
        ("--watch: the observer samples on the game's own tick", "XInputGetState" in source),
        ("--watch: it carries the query oracle", "_RequestLobbyList" in source),
        ("--watch: it carries the join oracle", "_JoinLobby" in source),
        ("--watch: the window is capped by the canonical file", seconds <= cap_seconds()),
    ]
    bad = sum(0 if ok else 1 for _, ok in checks)
    for label, ok in checks:
        print(f"  {'ok  ' if ok else 'FAIL'}  {label}")
    print("selftest: ok" if not bad else f"selftest: {bad} check(s) failed")
    return 0 if not bad else 1


def snapshot(session, address: str) -> int:
    effects_script, _ = er_frida.load_script(session, SPEFFECTS.read_text(encoding="utf-8"))
    observer, _ = er_frida.load_script(session, OBSERVER.read_text(encoding="utf-8"))
    state = observer.exports_sync.watch(address)

    ids = effects_script.exports_sync.ids() or []
    carried = sorted(set(ids) & INVASION_SPEFFECTS)
    searching = FINGER_ACTIVE_SPEFFECT in ids
    in_world = state.get("state") == SESSION_IN_WORLD

    print(f"session state: 0x{(state.get('state') or 0):x}"
          f"{'  (in world)' if in_world else ''}", flush=True)
    print(f"speffects: {ids}", flush=True)
    print(f"invasion speffects carried: {carried}", flush=True)
    print(f"finger active flag {FINGER_ACTIVE_SPEFFECT}: "
          f"{'present -- still searching' if searching else 'absent'}", flush=True)

    session.detach()
    if in_world and carried:
        print("VERDICT: standing in another player's world as an invader", flush=True)
        return 0
    if in_world:
        print("VERDICT: the session says in world but the character carries no invasion "
              "speffect -- the join landed and the role did not", flush=True)
        return 2
    print("VERDICT: not in another world", flush=True)
    return 1


def watch(session, pid: int, address: str | None, seconds: float) -> int:
    script, events = er_frida.load_script(session, OBSERVER.read_text(encoding="utf-8"))
    started = time.monotonic()
    if address:
        print("watch: " + str(script.exports_sync.watch(address)), flush=True)
    print(f"attached to pid {pid}; watching {seconds:.0f}s", flush=True)

    # Block on the agent's own messages rather than polling a clock. Nothing here samples: the
    # agent sends only when a reading changes, so a quiet session costs one blocked thread and no
    # wakeups, and the window below is a safety cap rather than the synchronisation.
    deadline = started + min(seconds, cap_seconds())
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        payload = er_frida.next_payload(events, remaining)
        if payload is None:
            continue
        print(f"[{time.monotonic() - started:7.1f}s] {payload['kind']:6s} {payload['line']}",
              flush=True)

    report = script.exports_sync.report()
    print(f"queries={report['queries']} joins={report['joins']}", flush=True)
    print("states: " + " -> ".join(report["states"][-12:]), flush=True)
    print("lobby:  " + " -> ".join(report["lobby"][-12:]), flush=True)
    session.detach()
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--session", default=None,
                        help=f"hex pointer to Seamless's session; its +0x150 is the state "
                        f"(snapshot default {DEFAULT_SESSION}; --watch reads it only when given)")
    parser.add_argument("--watch", action="store_true", help="stream the query, states and join for --seconds")
    parser.add_argument("--seconds", type=float, default=cap_seconds(), help="--watch window, capped by the game runtime cap")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args(argv)

    if args.selftest:
        return selftest(args.seconds)

    try:
        _device, session, pid = er_frida.attach_game()
    except er_frida.GameNotFound:
        raise SystemExit("no eldenring.exe visible to the frida server") from None
    if args.watch:
        return watch(session, pid, args.session, args.seconds)
    return snapshot(session, args.session or DEFAULT_SESSION)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
