#!/usr/bin/env python3
"""Warp the running game to block-local coordinates through `scripts/frida/warp-to-point.js`.

Three modes over the one agent; the server has to be up already (`python3 scripts/er-frida-up.py`).

Warp once (the default) and report what the engine did. Two mechanisms, chosen automatically:
when the target block is the block the player is in, the engine's in-map teleport moves the
player with no area reload (placed assets and any runtime change to them survive); otherwise the
area-reload warp runs. `--local` / `--reload` force one. `local_warp` below carries the mechanism
and its proof. This attaches, arms a one-shot hook on the per-frame heads-up-display pass, queues
the destination, waits for the hook to report, and detaches.

`sweep TARGETS.jsonl` warps to each candidate spawn point in turn and measures what happens to the
player. It is the ground-truth harness the offline audits are scored against: for every target it
warps, waits for the load to finish, then dwells and polls the player's own vitals, so the verdict
comes from the engine rather than from a guess about geometry:

  hp                  `CSChrDataModule+0x138`, the field `GetHpRate` divides
  onSolidGround       `CSChrPhysicsModule+0x92`, the field `ChrIns::IsStandingOnSolidGround` reads
  position            `CSChrPhysicsModule+0x70`, physics space

`onSolidGround` is the discriminator, not death. A point can drop the player a long way into
water, a load boundary, or a bottomless area that reloads them rather than killing them, and a
point can also sit five metres up with a harmless landing. Recording all three separates those.
Each row is written as it completes, so the run can be read while it is still going and a crash
loses only the point in flight.

`trace BLOCK X Y Z` warps to one point and prints the raw height trace, to tell a bad point from a
bad harness. The first sweep labelled 14 of its first 64 points `fell`, and every one dropped from
its arrival height to roughly `y = 0` -- 752 from 755, 1288 from 1295, 1696 from 1699. A hole in
the floor drops the player to the next surface, not to the world origin, so that signature read as
the map unloading underneath them rather than as a defect in the spawn point. A trace settles such
a question by printing every sample instead of a verdict: a point that is genuinely unsupported
falls immediately and keeps falling; a streaming artifact stands first, then drops.

A block name is accepted instead of a raw id, because the id is the name's four fields in
reverse byte order and hand-assembling it is how a warp lands in the wrong area:
`m30_10_00_00` is `0x1e0a0000`.

Usage:
    uv run --with frida python3 scripts/er-warp-to.py m30_10_00_00 -105.59 751.49 167.70 --yaw-deg 152.55
    uv run --with frida python3 scripts/er-warp-to.py m60_42_36_00 -36.96 106.3 82.48   # local
    uv run --with frida python3 scripts/er-warp-to.py --where
    uv run --with frida python3 scripts/er-warp-to.py sweep targets.jsonl --out results.jsonl
    uv run --with frida python3 scripts/er-warp-to.py trace m60_39_50_00 -42.0 755.0 11.0 --dwell 40
    python3 scripts/er-warp-to.py --selftest
"""

from __future__ import annotations

import argparse
import json
import math
import os
import queue
import re
import sys
import time

ENDPOINT = os.environ.get("ER_FRIDA_ENDPOINT", "127.0.0.1:27042")
AGENT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "frida", "warp-to-point.js")
BLOCK_NAME = re.compile(r"^m(\d{2})_(\d{2})_(\d{2})_(\d{2})$")
# Ceiling on any single blocking wait for an agent message.
MAX_WAIT_SECONDS = 30.0
# How long to wait for the frame after the kick before detaching anyway. Bounded by the same
# ceiling; the pass may not run while the load it started is in progress.
KICK_CONSUMED_WAIT_SECONDS = 30.0

# sweep: how far the player may settle from the request and still count as "arrived there".
ARRIVAL_RADIUS = 12.0
# sweep: a drop larger than this during the dwell is a fall, not a step down.
FALL_METRES = 10.0
# `CSSessionManagerImp+0x10`, the value `TriggerAreaReload` requires before entering the
# map re-entry, and `BlockId` none.
PROTOCOL_STATE_IN_GAME = 6
BLOCK_ID_NONE = "0xffffffff"
# How long past one sample period to wait for the per-frame pass before reading directly. Above
# 1 so ordinary frame jitter does not trigger a direct read beside every frame sample.
FRAME_GRACE = 1.5


# --- shared: block ids, the agent, its messages ---------------------------------------------


def block_id(name) -> int:
    """`m30_10_00_00` -> `0x1e0a0000`; a `0x` string or an int passes through.

    The in-memory `BlockId` holds area, block, region and index in the order the name writes
    them, which is the reverse of the order the `.aip` file stores them in. Checked against a
    measured live value: `m61_53_41_00` reads `0x3d352900`. The agent writes this u32 as the
    `MoveMapStep` block and compares it with `ChrIns+0x30` (`ChrIns::GetBlockId`) for a local
    warp, so the encoding is the engine's own. An int passes through for a sweep target whose
    `map` is already an id.
    """
    if isinstance(name, int):
        return name
    if name.startswith("0x"):
        return int(name, 16)
    m = BLOCK_NAME.match(name)
    if not m:
        raise ValueError(f"not a block name or 0x id: {name}")
    area, block, region, index = (int(g) for g in m.groups())
    for field, value in (("area", area), ("block", block), ("region", region), ("index", index)):
        if not 0 <= value <= 0xFF:
            raise ValueError(f"{field} out of range in {name}")
    return (area << 24) | (block << 16) | (region << 8) | index


def attach(messages: queue.Queue):
    """Attach to eldenring.exe through the Frida server and load the warp agent.

    Every agent message goes onto `messages`. Returns (session, script, pid).
    """
    import frida

    dev = frida.get_device_manager().add_remote_device(ENDPOINT)
    pid = None
    for proc in dev.enumerate_processes():
        if proc.name.lower() == "eldenring.exe":
            pid = proc.pid
            break
    if pid is None:
        sys.exit(f"eldenring.exe not visible through {ENDPOINT}; is the game running?")
    session = dev.attach(pid)
    script = session.create_script(open(AGENT, encoding="utf-8").read())
    script.on("message", lambda m, d: messages.put(m))
    script.load()
    return session, script, pid


def wait_for_message(messages: queue.Queue, kind: str, seconds: float):
    """Block on the agent's message queue until a `send()` of type `kind` arrives.

    Returns the payload, or `None` once `seconds` (capped at `MAX_WAIT_SECONDS`) have passed.
    Agent errors are printed as they arrive rather than swallowed, since a script exception
    is the usual reason the wanted message never comes.
    """
    deadline = time.monotonic() + min(seconds, MAX_WAIT_SECONDS)
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return None
        try:
            message = messages.get(timeout=remaining)
        except queue.Empty:
            return None
        if message.get("type") == "error":
            print(f"agent error: {message.get('description')}", file=sys.stderr)
            continue
        if message.get("type") != "send":
            continue
        payload = message.get("payload") or {}
        if payload.get("type") == kind:
            return payload


class VitalsStream:
    """Vitals samples sent by the agent from the game's own per-frame pass.

    The agent reads the player on the main thread at a frame boundary and `send()`s a sample at
    most once per period; this side blocks on the message queue for the next one. When no frame
    sample arrives within `FRAME_GRACE` periods -- the pass does not run during a load or a
    softlocked session -- it takes one direct `vitals()` read instead, tagged `source: rpc`, so a
    stalled pass shows up as such rather than as a gap.

    Warp reports from the same hook are kept in `warps`, so the frame a warp executed on is known
    and samples from before it can be told apart.
    """

    def __init__(self, script, messages: queue.Queue, period: float):
        self.script = script
        self.messages = messages
        self.period = period
        self.warps: list[dict] = []
        self.errors: list[str] = []

    def start(self) -> None:
        self.script.exports_sync.stream(int(self.period * 1000))

    def stop(self) -> None:
        self.script.exports_sync.unstream()

    def drain(self) -> None:
        """Drop queued samples, keeping warp reports."""
        while True:
            try:
                message = self.messages.get_nowait()
            except queue.Empty:
                return
            self._take(message)

    def _take(self, message: dict):
        """Record a non-sample message; return the vitals payload if it was a sample."""
        if message.get("type") == "error":
            self.errors.append(str(message.get("description")))
            print(f"agent error: {message.get('description')}", file=sys.stderr, flush=True)
            return None
        if message.get("type") != "send":
            return None
        payload = message.get("payload") or {}
        if payload.get("type") == "warp":
            self.warps.append(payload["report"])
        elif payload.get("type") == "vitals":
            return payload["vitals"]
        return None

    def next(self) -> dict:
        """The next sample: a frame sample if one arrives in time, else one direct read."""
        deadline = time.monotonic() + min(self.period * FRAME_GRACE, MAX_WAIT_SECONDS)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            try:
                message = self.messages.get(timeout=remaining)
            except queue.Empty:
                break
            v = self._take(message)
            if v is not None:
                return v
        return self.script.exports_sync.vitals()

    def wait_warp(self, seconds: float):
        """The report of the warp just queued, or `None` after `seconds` (capped)."""
        deadline = time.monotonic() + min(seconds, MAX_WAIT_SECONDS)
        while not self.warps:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return None
            try:
                message = self.messages.get(timeout=remaining)
            except queue.Empty:
                return None
            self._take(message)
        return self.warps.pop(0)


# --- warp once --------------------------------------------------------------------------------


def local_warp(script, session, messages: queue.Queue, bid: int, args, yaw) -> int:
    """The in-map teleport: the engine's own `ChrIns` warp request, no area reload.

    Mechanism (2.7.2.0, eldenring-deobf-1.17.2.bin): the EMEVD WarpCharacterAndCopyFloor body at
    `0x1405f8a90` reads the target in physics space and calls
    `0x1403fa660(ChrIns*, FloatVector4* pos, FloatVector4* euler)` (at `+0x7d`), then sets
    `ChrIns+0x1c4 |= 2`. That call only queues the move -- `ChrCtrl+0x100` position, `+0x110`
    euler, `+0xfc |= 3` -- and the character update drains it next frame through
    `ChrCtrl::UpdatePositions` (`ForceSetPosition` + `SetOrientation` + the Havok proxy). Nothing
    is unloaded, so placed assets keep their instances and whatever a Frida agent changed on them.
    The block-local target goes through `ConvertBlockCoordsToPhysicsCoords` first, a pure
    translation by the block origin. See `scripts/frida/warp-to-point.js` for the details and
    bd `er-local-warp-no-reload-1171-2026-10-17` for the live proof.
    """
    print(
        f"local warp to {args.block} ({bid:#010x}) ({args.x}, {args.y}, {args.z}) "
        + ("keeping facing" if yaw is None else f"yaw={yaw:.4f} rad")
    )
    script.exports_sync.local_warp(
        bid, args.x, args.y, args.z, yaw, not args.no_pin_ground, bool(args.local)
    )
    warp = wait_for_message(messages, "warp", args.wait)
    if warp is None:
        print("the per-frame hook never fired -- the game is probably not in a world yet")
        session.detach()
        return 2
    report = warp["report"]
    print(json.dumps(report, indent=1))
    if not report.get("requested"):
        session.detach()
        return 3
    drained = wait_for_message(messages, "local-drained", args.wait)
    if drained is None:
        print("the move request was never drained (ChrCtrl+0xfc still set)")
    else:
        print(
            f"drained on frame {drained['frame']} ({drained['elapsed']} after the request), "
            f"{drained['distFromTarget']:.3f} m from the target, "
            f"lastGrounded pinned={drained['pinned']}"
        )
    settled = wait_for_message(messages, "local-settled", args.wait)
    session.detach()
    if settled is None:
        print("no settle report")
        return 4
    print(json.dumps(settled, indent=1))
    state = settled.get("state") or {}
    print(
        f"settled {settled.get('distFromTarget', float('nan')):.3f} m from the target, "
        f"standing={state.get('standing')}, block {state.get('playerBlock')}"
    )
    return 0 if drained is not None else 4


def cmd_to(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("block", nargs="?", help="block name such as m30_10_00_00, or 0x1e0a0000")
    ap.add_argument("x", nargs="?", type=float)
    ap.add_argument("y", nargs="?", type=float)
    ap.add_argument("z", nargs="?", type=float)
    ap.add_argument(
        "--yaw-deg",
        type=float,
        help="MSB rotations are degrees (reload default 0; local default keeps the current facing)",
    )
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument(
        "--local",
        action="store_true",
        help="force the in-map teleport (no area reload), even into another resident block",
    )
    mode.add_argument(
        "--reload", action="store_true", help="force the area-reload warp even inside the player's block"
    )
    ap.add_argument(
        "--no-pin-ground",
        action="store_true",
        help="local only: leave lastGroundedPosition alone, so a downward warp charges the fall "
        "from where the player stood before",
    )
    ap.add_argument("--yaw-rad", type=float, help="aip yaw is already radians")
    ap.add_argument("--where", action="store_true", help="report the current block and exit")
    ap.add_argument(
        "--probe",
        action="store_true",
        help="read the player's settled physics position, and where the given point lands in "
        "that same space, without warping",
    )
    ap.add_argument(
        "--wait",
        type=float,
        default=12.0,
        help=f"seconds to wait for the hook (capped at {MAX_WAIT_SECONDS:g})",
    )
    ap.add_argument("--selftest", action="store_true", help="every mode's offline checks")
    args = ap.parse_args(argv)

    if args.selftest:
        return selftest()

    messages: queue.Queue = queue.Queue()
    session, script, pid = attach(messages)

    if args.where:
        print(json.dumps(script.exports_sync.where(), indent=1))
        session.detach()
        return 0

    if args.block is None or args.x is None or args.y is None or args.z is None:
        session.detach()
        ap.error("need block x y z (or --where)")

    ready = script.exports_sync.ready()
    print(f"attached pid={pid} base={ready['base']} block={ready['block']} spawnFlag={ready['spawnFlag']}")

    if args.yaw_rad is not None:
        yaw = args.yaw_rad
    elif args.yaw_deg is not None:
        yaw = math.radians(args.yaw_deg)
    else:
        yaw = None
    bid = block_id(args.block)
    if not args.probe:
        here = script.exports_sync.where().get("player") or {}
        player_block = int(here.get("playerBlock") or "0x0", 16)
        local = args.local or (not args.reload and player_block == bid)
        print(
            f"player block {player_block:#010x}, target {bid:#010x}: "
            + ("local (no reload)" if local else "area reload")
        )
        if local:
            return local_warp(script, session, messages, bid, args, yaw)
    if yaw is None:
        yaw = 0.0
    if args.probe:
        print(f"probing {args.block} ({bid:#010x}) ({args.x}, {args.y}, {args.z})")
        script.exports_sync.probe(bid, args.x, args.y, args.z)
    else:
        print(
            f"warping to {args.block} ({bid:#010x}) "
            f"({args.x}, {args.y}, {args.z}) yaw={yaw:.4f} rad"
        )
        script.exports_sync.warp(bid, args.x, args.y, args.z, yaw)

    warp = wait_for_message(messages, "warp", args.wait)
    report = warp["report"] if warp is not None else None

    if report is None:
        print("the per-frame hook never fired -- the game is probably not in a world yet")
        session.detach()
        return 2

    print(json.dumps(report, indent=1))
    if args.probe:
        player = report.get("player")
        target = report.get("targetInPhysics")
        if player and target:
            dy = player["y"] - target["y"]
            flat = math.dist(
                (player["x"], player["z"]), (target["x"], target["z"])
            )
            print(f"settled {dy:+.2f} m in y and {flat:.2f} m horizontally from the request")
        session.detach()
        return 0
    # Let the stage kick be consumed before the trampoline is removed from under the thread: the
    # agent reports the first frame after the one that kicked, which means the main thread has
    # left that hook invocation and run the stage machine once more.
    if report.get("kicked"):
        after = wait_for_message(messages, "frame-after-kick", KICK_CONSUMED_WAIT_SECONDS)
        if after is None:
            print(
                f"no frame after the kick within {KICK_CONSUMED_WAIT_SECONDS:g}s; detaching anyway"
            )
        else:
            print(f"kick on frame {after['kickedOnFrame']}, next frame {after['frame']} ran")
    session.detach()
    return 0 if report.get("kicked") else 3


# --- sweep ------------------------------------------------------------------------------------


def classify(arrival, samples, target_y):
    """Verdict for one dwell, from the samples alone."""
    if not samples:
        return "no-samples"
    hps = [s["hp"] for s in samples if s.get("hp") is not None]
    if hps and min(hps) <= 0:
        return "died"
    ys = [s["player"]["y"] for s in samples if s.get("player")]
    grounded = [s["onSolidGround"] for s in samples if s.get("onSolidGround") is not None]
    if ys and arrival is not None and (arrival - min(ys)) > FALL_METRES:
        return "fell"
    if grounded and not any(grounded):
        return "never-grounded"
    # Health wobbles by a few points every second from regeneration and chip, so any change at
    # all labelled 58 of 64 points `took-damage` and buried the signal. Only a loss worth a
    # twentieth of the bar counts.
    if hps and (max(hps) - min(hps)) > max(1, int(0.05 * max(hps))):
        return "took-damage"
    return "stood"


def ready_to_warp(v):
    """Is the game in a state where issuing another warp is safe?

    Four conditions, and the session one is why this function exists. `SetupMapReentry` writes
    `protocolState = WaitReentryToMap` as its first statement, so the gate is self-latching: a
    warp issued before the engine has driven the session back to `InGame` skips the re-entry and
    kicks the stage anyway. That softlocks the game with `protocolState = 7`, `mainPlayer = 0`
    and the spawn slot still armed -- measured live 2026-09-21 on the thirteenth warp of a sweep
    that did not check.
    """
    return (
        v.get("protocolState") == PROTOCOL_STATE_IN_GAME
        and v.get("spawnFlag") == 0
        and v.get("block") not in (None, BLOCK_ID_NONE)
        and v.get("player") is not None
        and (v.get("hp") or 0) > 0
    )


def wait_until_ready(stream, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        v = stream.next()
        if ready_to_warp(v):
            return v
    return None


def wait_for_arrival(stream, script, want_block, target, timeout):
    """Poll until the player is alive and the session is back `InGame` in the destination.

    The `protocolState == InGame` clause is the whole point, and leaving it out invents falls.
    While the load is still running, `GetPhysicsPosition` hands back the block-local coordinate
    the warp requested; the instant the session reaches `InGame` it hands back the real physics
    coordinate instead. Traced live 2026-09-21 on `m60_39_50_00` #5: `y = 755.52` with
    `ground=False` and `state=7` for a second and a half, then `state=6` and `y = 3.52` with
    `ground=True` in the very next sample. A dwell that began before that flip recorded a 752 m
    plunge that never happened -- which is exactly `arrival_y`, and why all fourteen of the first
    sweep's "falls" landed at `y` near zero regardless of map.

    Matching on position is therefore not enough either: during the load the position matches
    the request perfectly, because it is the request.

    The warp's own report comes first: it names the frame the warp ran on, and a sample from an
    earlier frame describes the place being left. A warp the agent refused never arrives, so it
    returns `None` at once rather than after the whole timeout.
    """
    deadline = time.monotonic() + timeout
    report = stream.wait_warp(timeout)
    if report is None or not report.get("kicked"):
        if report is not None:
            print(f"  warp not kicked: {json.dumps(report)}", flush=True)
        return None
    warp_frame = report.get("frame", 0)
    want = "0x%x" % want_block
    agreed = 0
    while time.monotonic() < deadline:
        v = stream.next()
        if v.get("frame", 0) < warp_frame:
            continue
        if (
            v.get("block") == want
            and v.get("protocolState") == PROTOCOL_STATE_IN_GAME
            and v.get("player")
            and v.get("hp") is not None
            and v["hp"] > 0
        ):
            p = v["player"]
            world = script.exports_sync.convert(want_block, target[0], target[1], target[2])
            if world is None:
                continue
            # All three axes, and twice in a row. `protocolState` reaches `InGame` up to one
            # sample before the position stops being reported block-local, so a check that
            # only looks at x and z can pass inside that window and then record the frame
            # switch as a plunge -- which is what four of the second sweep's points did, each
            # with `grounded` at 1.0 for the whole dwell, an impossible reading for a real
            # fall. Requiring y to agree too closes the window, and requiring two consecutive
            # agreements means a single straddling sample cannot open it again.
            if (
                math.dist((p["x"], p["y"], p["z"]), (world["x"], world["y"], world["z"]))
                <= ARRIVAL_RADIUS
            ):
                agreed += 1
                if agreed >= 2:
                    v["target_physics"] = world
                    return v
            else:
                agreed = 0
    return None


def cmd_sweep(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(prog="er-warp-to.py sweep",
                                 description="warp to each target in turn and record what happened")
    ap.add_argument("targets", help="jsonl with map/index/x/y/z/yaw per line")
    ap.add_argument("--out", help="jsonl to append results to")
    ap.add_argument(
        "--dwell", type=float, default=10.0, help="maximum seconds to watch after landing"
    )
    ap.add_argument(
        "--settle",
        type=float,
        default=1.0,
        help="leave the dwell once the player has been on solid ground this long",
    )
    ap.add_argument("--arrival-timeout", type=float, default=120.0)
    ap.add_argument(
        "--ready-timeout",
        type=float,
        default=90.0,
        help="seconds to wait for the session to return to InGame before aborting the sweep",
    )
    ap.add_argument("--rate", type=float, default=5.0, help="samples per second")
    ap.add_argument("--limit", type=int)
    args = ap.parse_args(argv)

    targets = [json.loads(line) for line in open(args.targets, encoding="utf-8") if line.strip()]
    if args.limit:
        targets = targets[: args.limit]

    if args.rate <= 0:
        ap.error("--rate must be positive")
    messages: queue.Queue = queue.Queue()
    session, script, pid = attach(messages)
    stream = VitalsStream(script, messages, 1.0 / args.rate)
    stream.start()
    print(f"attached pid={pid}; {len(targets)} targets, dwell {args.dwell}s", flush=True)
    out = open(args.out, "a", encoding="utf-8") if args.out else None

    for n, t in enumerate(targets, 1):
        bid = block_id(t["map"])
        yaw = t.get("yaw_rad")
        if yaw is None:
            yaw = math.radians(t.get("yaw_deg", 0.0))
        target = (t["x"], t["y"], t["z"])
        before = wait_until_ready(stream, args.ready_timeout)
        if before is None:
            last = script.exports_sync.vitals()
            print(
                f"[{n}/{len(targets)}] ABORT -- the game never came back to a warpable state "
                f"(protocolState={last.get('protocolState')} spawnFlag={last.get('spawnFlag')} "
                f"block={last.get('block')})",
                flush=True,
            )
            if out:
                out.write(json.dumps({"map": t["map"], "index": t.get("index"), "verdict": "aborted-not-ready"}) + "\n")
                out.flush()
            break
        # Anything queued so far describes the place being left.
        stream.drain()
        stream.warps.clear()
        script.exports_sync.warp(bid, t["x"], t["y"], t["z"], yaw)
        landed = wait_for_arrival(stream, script, bid, target, args.arrival_timeout)
        row = {
            "map": t["map"],
            "index": t.get("index"),
            "x": t["x"],
            "y": t["y"],
            "z": t["z"],
            "expected": t.get("expected"),
            "from_block": before.get("block"),
        }
        if landed is None:
            row["verdict"] = "never-arrived"
            row["samples"] = 0
        else:
            arrival_y = landed["player"]["y"]
            samples = []
            end = time.monotonic() + args.dwell
            # The dwell is a ceiling, not a duration. A good landing latches
            # `onSolidGround` within a few frames and there is nothing further to learn from
            # it, so the loop leaves as soon as the ground has held for `--settle` seconds;
            # only a point that never grounds spends the full budget. That is what makes a
            # 123-point sweep minutes rather than an hour, without weakening the one signal
            # a short fixed dwell would miss: a fall is exactly the case that does not exit
            # early.
            #
            # Settling is timed on the agent's clock (`t`, taken when the sample was read), so
            # queue latency on this side cannot stretch or shrink it.
            settled_since = None
            while time.monotonic() < end:
                v = stream.next()
                samples.append(v)
                read_at = v.get("t", 0) / 1000.0
                if v.get("onSolidGround") and (v.get("hp") or 0) > 0:
                    settled_since = settled_since if settled_since is not None else read_at
                    if read_at - settled_since >= args.settle:
                        break
                else:
                    settled_since = None
            row["arrival_y"] = arrival_y
            row["verdict"] = classify(arrival_y, samples, t["y"])
            row["samples"] = len(samples)
            ys = [s["player"]["y"] for s in samples if s.get("player")]
            row["min_y"] = min(ys) if ys else None
            row["drop"] = (arrival_y - min(ys)) if ys else None
            hps = [s["hp"] for s in samples if s.get("hp") is not None]
            row["min_hp"] = min(hps) if hps else None
            grounded = [s["onSolidGround"] for s in samples if s.get("onSolidGround") is not None]
            row["grounded_fraction"] = (
                round(sum(1 for g in grounded if g) / len(grounded), 3) if grounded else None
            )
        print(f"[{n}/{len(targets)}] {row['map']} #{row.get('index')} -> {row['verdict']}", flush=True)
        if out:
            out.write(json.dumps(row) + "\n")
            out.flush()

    if out:
        out.close()
    stream.stop()
    session.detach()
    return 0


# --- trace ------------------------------------------------------------------------------------


def shape(samples):
    """Describe a trace: when it first grounded, and when it first started falling."""
    first_ground = None
    fall_after_ground = None
    peak = None
    for t, v in samples:
        if v.get("player") is None:
            continue
        y = v["player"]["y"]
        peak = y if peak is None else max(peak, y)
        if v.get("onSolidGround"):
            if first_ground is None:
                first_ground = t
        elif first_ground is not None and fall_after_ground is None and peak - y > 5.0:
            fall_after_ground = t
    return first_ground, fall_after_ground


def cmd_trace(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(prog="er-warp-to.py trace",
                                 description="warp to one point and print every height sample")
    ap.add_argument("block")
    ap.add_argument("x", type=float)
    ap.add_argument("y", type=float)
    ap.add_argument("z", type=float)
    ap.add_argument("--dwell", type=float, default=40.0)
    ap.add_argument("--rate", type=float, default=4.0)
    args = ap.parse_args(argv)
    if args.rate <= 0:
        ap.error("--rate must be positive")

    messages: queue.Queue = queue.Queue()
    session, script, _ = attach(messages)
    # Samples come from the game's per-frame pass at `--rate`; while that pass is not running
    # (the load itself), each one is a direct read instead, and `src` says which.
    stream = VitalsStream(script, messages, 1.0 / args.rate)
    stream.start()

    script.exports_sync.warp(block_id(args.block), args.x, args.y, args.z, 0.0)
    print(f"warped to {args.block} ({args.x}, {args.y}, {args.z}); tracing {args.dwell}s")
    start = time.monotonic()
    samples = []
    while time.monotonic() - start < args.dwell:
        v = stream.next()
        t = round(time.monotonic() - start, 2)
        samples.append((t, v))
        p = v.get("player")
        print(
            f"  t={t:6.2f} block={v.get('block')} "
            f"y={('%9.2f' % p['y']) if p else '   -     '} "
            f"ground={v.get('onSolidGround')} hp={v.get('hp')} state={v.get('protocolState')} "
            f"src={v.get('source')}",
            flush=True,
        )
    for report in stream.warps:
        print(f"warp report: frame={report.get('frame')} kicked={report.get('kicked')}")
    g, f = shape(samples)
    print(f"\nfirst grounded at t={g}, started falling after grounding at t={f}")
    stream.stop()
    session.detach()
    return 0


# --- selftest ---------------------------------------------------------------------------------


def selftest_block_and_messages() -> list[str]:
    failures = []
    cases = {
        "m61_53_41_00": 0x3D352900,
        "m30_10_00_00": 0x1E0A0000,
        "m12_02_00_00": 0x0C020000,
        "m60_37_52_00": 0x3C253400,
        "m60_50_38_00": 0x3C322600,
        "0xdeadbeef": 0xDEADBEEF,
        0x3C322600: 0x3C322600,
    }
    for name, want in cases.items():
        got = block_id(name)
        if got != want:
            failures.append(f"block_id({name}) = {got:#x}, want {want:#x}")
    for bad in ("m30_10_00", "stormveil", "m30_10_00_00_00"):
        try:
            block_id(bad)
        except ValueError:
            continue
        failures.append(f"block_id({bad}) should have refused")
    if not os.path.exists(AGENT):
        failures.append(f"agent missing: {AGENT}")

    # The message wait: skips other traffic, surfaces the wanted payload, and gives up when the
    # queue stays empty instead of blocking forever.
    q: queue.Queue = queue.Queue()
    q.put({"type": "log", "payload": "noise"})
    q.put({"type": "send", "payload": {"type": "vitals"}})
    q.put({"type": "send", "payload": {"type": "warp", "report": {"kicked": True}}})
    got = wait_for_message(q, "warp", 1.0)
    if not got or not got["report"].get("kicked"):
        failures.append(f"wait_for_message did not return the warp payload: {got}")
    if wait_for_message(q, "warp", 0.05) is not None:
        failures.append("wait_for_message returned a payload from an empty queue")
    return failures


def selftest_sweep() -> list[str]:
    failures = []

    def s(hp, y, ground):
        return {"hp": hp, "player": {"x": 0.0, "y": y, "z": 0.0}, "onSolidGround": ground}

    checks = [
        ("died", classify(10.0, [s(500, 10.0, True), s(0, 10.0, True)], 10.0)),
        ("fell", classify(10.0, [s(500, 10.0, False), s(500, -80.0, False)], 10.0)),
        ("never-grounded", classify(10.0, [s(500, 10.0, False), s(500, 9.5, False)], 10.0)),
        ("stood", classify(10.0, [s(500, 10.0, True), s(500, 10.0, True)], 10.0)),
        ("took-damage", classify(10.0, [s(400, 10.0, True), s(500, 10.0, True)], 10.0)),
        # Regeneration and chip move health by a few points every second; that is standing
        # still, not damage, and calling it damage labelled 58 of 64 points on the second run.
        ("stood", classify(10.0, [s(2717, 10.0, True), s(2637, 10.0, True)], 10.0)),
        ("no-samples", classify(10.0, [], 10.0)),
    ]
    for want, got in checks:
        if got != want:
            failures.append(f"classify: want {want}, got {got}")
    # A fall that ends in death is reported as death, because that is the stronger fact.
    got = classify(10.0, [s(500, 10.0, False), s(0, -400.0, False)], 10.0)
    if got != "died":
        failures.append(f"fall-then-death: want died, got {got}")

    # The readiness gate. Each clause is one way the sweep softlocked the game on 2026-09-21,
    # so each is tested by removing it alone from an otherwise-ready reading.
    ready = {
        "protocolState": PROTOCOL_STATE_IN_GAME,
        "spawnFlag": 0,
        "block": "0x1e0a0000",
        "player": {"x": 0.0, "y": 0.0, "z": 0.0},
        "hp": 500,
    }
    if not ready_to_warp(ready):
        failures.append("ready_to_warp rejected a ready reading")
    for field, value in (
        ("protocolState", 7),
        ("spawnFlag", 1),
        ("block", BLOCK_ID_NONE),
        ("player", None),
        ("hp", 0),
    ):
        bad = dict(ready)
        bad[field] = value
        if ready_to_warp(bad):
            failures.append(f"ready_to_warp accepted {field}={value}")
    return failures


def selftest_stream() -> list[str]:
    """`VitalsStream` against a stand-in script, no game needed."""
    failures = []

    class Exports:
        def __init__(self):
            self.direct_reads = 0

        def vitals(self):
            self.direct_reads += 1
            return {"source": "rpc", "frame": 9, "t": 0}

        def stream(self, period_ms):
            return 0

        def unstream(self):
            return 0

    class Script:
        def __init__(self):
            self.exports_sync = Exports()

    def sample(frame):
        return {"type": "send", "payload": {"type": "vitals", "vitals": {"frame": frame, "source": "frame"}}}

    q: queue.Queue = queue.Queue()
    script = Script()
    stream = VitalsStream(script, q, 0.02)

    q.put(sample(3))
    got = stream.next()
    if got.get("source") != "frame" or got.get("frame") != 3:
        failures.append(f"next() did not return the queued frame sample: {got}")
    got = stream.next()
    if got.get("source") != "rpc" or script.exports_sync.direct_reads != 1:
        failures.append(f"next() on a silent pass did not fall back to one direct read: {got}")

    q.put(sample(4))
    q.put({"type": "send", "payload": {"type": "warp", "report": {"kicked": True, "frame": 5}}})
    q.put(sample(5))
    report = stream.wait_warp(1.0)
    if not report or report.get("frame") != 5:
        failures.append(f"wait_warp did not return the warp report: {report}")
    got = stream.next()
    if got.get("frame") != 5:
        failures.append(f"the sample after the warp report was lost: {got}")

    q.put(sample(6))
    q.put({"type": "send", "payload": {"type": "warp", "report": {"kicked": True, "frame": 7}}})
    stream.drain()
    if not q.empty() or len(stream.warps) != 1:
        failures.append("drain() should empty the queue and keep the warp report")
    stream.warps.clear()
    if stream.wait_warp(0.02) is not None:
        failures.append("wait_warp returned a report from an empty queue")
    return failures


def selftest_trace() -> list[str]:
    failures = []

    def v(y, ground):
        return {"player": {"x": 0.0, "y": y, "z": 0.0}, "onSolidGround": ground, "hp": 500}

    # Stood the whole time: grounded early, never fell.
    g, f = shape([(0.0, v(10.0, True)), (1.0, v(10.0, True))])
    if g != 0.0 or f is not None:
        failures.append(f"stood: {g} {f}")
    # Never grounded: a point that is genuinely unsupported.
    g, f = shape([(0.0, v(10.0, False)), (1.0, v(-50.0, False))])
    if g is not None or f is not None:
        failures.append(f"never grounded: {g} {f}")
    # The artifact signature: grounded, then the floor goes away.
    g, f = shape([(0.0, v(10.0, True)), (1.0, v(10.0, True)), (2.0, v(-40.0, False))])
    if g != 0.0 or f != 2.0:
        failures.append(f"ground-then-fall: {g} {f}")
    return failures


def selftest() -> int:
    failures = []
    for case in (selftest_block_and_messages, selftest_sweep, selftest_stream, selftest_trace):
        found = case()
        print(f"{case.__name__}: {len(found)} failure(s)")
        failures += found
    for f in failures:
        print(f"FAIL {f}")
    print("selftest: " + ("FAILED" if failures else "ok"))
    return 1 if failures else 0


MODES = {"sweep": cmd_sweep, "trace": cmd_trace}


def main() -> int:
    if len(sys.argv) > 1 and sys.argv[1] in MODES:
        return MODES[sys.argv[1]](sys.argv[2:])
    return cmd_to(sys.argv[1:])


if __name__ == "__main__":
    sys.exit(main())
