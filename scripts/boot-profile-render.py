#!/usr/bin/env python3
"""Render a boot-sequence profile from a runtime-probe artifact dir.

Inputs (in the run dir):
  * er-quickload-autoload-debug.log  -- `[+<ms>ms] <tag>: ...` phase markers
  * er-quickload-profile.jsonl       -- per-sample, per-thread CPU counters (from the DLL profiler)
  * readiness-result.json          -- optional; runtime_module_base fallback, launch timing

Outputs (written into the run dir):
  * boot-profile-report.md         -- phase waterfall table + per-phase CPU verdict + hot threads
  * boot-profile-timeline.svg      -- waterfall + utilization + active-thread-count + per-thread heat

The key signal for "missed parallelization": a phase with large wall-clock but ~1 active thread and
low total CPU utilization across N cores is serialized -- a candidate to parallelize.

Two more readings of the same `er-quickload-profile.jsonl`, printed instead of the report:

  --stacks T0 T1   Find the driver loop of a boot phase. For main-thread samples (the busiest
                   thread by CPU) in [T0, T1] ms, histogram the addresses in each sample's `stk`
                   (stack scan). A spurious in-module pointer appears rarely; a real persistent
                   ancestor (the phase driver and its callers) appears in most samples, so ranking
                   by frequency isolates the real call chain above a hot leaf and tells whether the
                   phase is a loop over independent items. Symbolize the addresses with the Ghidra
                   MCP lookups (`scripts/ghidra/mcp-up.sh`).

  --attribute [LO_MS [HI_MS [DLL_SIZE]]]
                   Attribute the samples to threads, and our DLL's samples to functions, answering
                   the one question that decides whether our code slows a load down: how many of the
                   game main thread's ticks execute under our DLL? A sample whose rip is in our DLL
                   is self time; one whose *stack* touches our DLL is inclusive time (the main thread
                   is inside our hook, whatever it calls). Inclusive main-thread time sits on the
                   critical path; a worker thread's self time does not on a 16-core host, and
                   reporting it as if it did mistakes a concurrent cost for a serial one. Needs the
                   `build ... base=` banner line in the file. The rvas are module-relative, so they
                   feed `llvm-symbolizer --obj=<dll> --relative-address <rva>`.

Usage:
  boot-profile-render.py <run_dir>
  boot-profile-render.py <run_dir | profile.jsonl> --stacks T0 T1
  boot-profile-render.py <run_dir | profile.jsonl> --attribute [LO_MS [HI_MS [DLL_SIZE]]]
  boot-profile-render.py --selftest
"""
from __future__ import annotations

import argparse
import collections
import json
import re
import sys
import tempfile
from collections import Counter
from pathlib import Path

PROFILE_NAME = "er-quickload-profile.jsonl"

# Ordered boot milestones: (regex on the log message, short label). First match's ms is the marker.
MILESTONES = [
    (r"^safe_input hook ExitProcess", "dll_attach"),
    (r"^boot-phase: cstask_instance_ready", "cstask_instance_ready"),
    (r"^boot-phase: first_game_frame", "first_game_frame"),
    (r"^force-offline: cleared", "force_offline_cleared"),
    (r"^pab-advance: press-any-button job READY", "press_any_button_ready"),
    (r"^pab-advance: \*\*\* SET", "press_any_button_dismissed"),
    (r"^native_title_job: captured title owner", "title_owner_captured"),
    (r"^title-accept-byte: set", "menu_open"),
    (r"^network-check-shortcircuit: forced", "network_check"),
    (r"^show-progress: PASS-THROUGH", "save_data_read"),
    (r"^own-load-stream: frame=0\b", "world_stream_begin"),
    (r"^EVENT T_controllable", "in_world_controllable"),
]

CPU_ACTIVE_MS_THRESH = 0.2  # per-interval per-thread CPU ms above which a thread counts as "active"


def parse_log(path: Path) -> list[tuple[int, str]]:
    """Return [(ms, message)] for every `[+<ms>ms] <message>` line."""
    out = []
    if not path.exists():
        return out
    rx = re.compile(r"^\[\+(\d+)ms\]\s+(.*)$")
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        m = rx.match(line)
        if m:
            out.append((int(m.group(1)), m.group(2)))
    return out


def extract_milestones(log: list[tuple[int, str]]) -> list[tuple[str, int]]:
    found: dict[str, int] = {}
    for ms, msg in log:
        for rx, label in MILESTONES:
            if label not in found and re.search(rx, msg):
                found[label] = ms
    # Sort by actual time: some markers (e.g. the early own-stream observer) interleave, so
    # milestones declaration order is not the wall-clock order. Time order = correct waterfall.
    return sorted(((label, found[label]) for _, label in MILESTONES if label in found), key=lambda kv: kv[1])


def load_profile(path: Path) -> tuple[int, dict, list[dict]]:
    """Return (dll_base, header, ticks) from one profiler jsonl.

    The build banner (`build git=... base=0x...`) carries our DLL's base, the `kind: header` line
    the run's settings, and every other json line with an `ms` is one tick as the profiler wrote
    it. Anything else is skipped. A missing file reads as empty.
    """
    dll_base = 0
    header: dict = {}
    ticks: list[dict] = []
    if not path.exists():
        return dll_base, header, ticks
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if line.startswith("build "):
            for token in line.split():
                if token.startswith("base="):
                    dll_base = int(token.split("=", 1)[1], 16)
            continue
        if not line.startswith("{"):
            continue
        try:
            obj = json.loads(line)
        except ValueError:
            continue
        if obj.get("kind") == "header":
            header = obj
        elif "ms" in obj:
            ticks.append(obj)
    return dll_base, header, ticks


def parse_profile(path: Path):
    """Return (header, samples) where samples = [{'ms':int,'t':{tid:(cy,k,u,rip,name)}}]."""
    _, header, ticks = load_profile(path)
    samples = []
    for obj in ticks:
        threads = {}
        for t in obj.get("t", []):
            threads[t["id"]] = (
                t.get("cy", 0), t.get("k", 0), t.get("u", 0), t.get("rip"), t.get("n"),
            )
        samples.append({"ms": obj["ms"], "t": threads})
    return header, samples


def cpu_intervals(samples):
    """Per consecutive-sample interval: dt_ms and per-tid CPU-ms (kernel+user delta, 100ns->ms)."""
    intervals = []
    for a, b in zip(samples, samples[1:]):
        dt = b["ms"] - a["ms"]
        if dt <= 0:
            continue
        per_tid = {}
        for tid, (_, k2, u2, _, _) in b["t"].items():
            if tid in a["t"]:
                _, k1, u1, _, _ = a["t"][tid]
                d = (k2 + u2) - (k1 + u1)  # 100ns units
                if d > 0:
                    per_tid[tid] = d / 1e4  # -> ms
        intervals.append({"t0": a["ms"], "t1": b["ms"], "dt": dt, "cpu": per_tid})
    return intervals


def thread_names(samples):
    names = {}
    for s in samples:
        for tid, (_, _, _, _, n) in s["t"].items():
            if n and tid not in names:
                names[tid] = n
    return names


def fmt_ms(ms):
    return f"{ms/1000:.2f}s"


def phase_windows(milestones, end_ms):
    """[(label, t0, t1)] from consecutive milestones; last extends to end_ms."""
    wins = []
    for i, (label, t0) in enumerate(milestones):
        t1 = milestones[i + 1][1] if i + 1 < len(milestones) else end_ms
        wins.append((f"{label} → {milestones[i+1][0]}" if i + 1 < len(milestones) else f"{label} → end", t0, t1))
    return wins


def verdict(util, max_active, wall_ms, busiest_frac):
    """Classify a phase.

    `busiest_frac` = (CPU ms of the single busiest thread) / wall_ms. A value near 1.0 means one
    thread was pegged for the whole phase. Combined with low all-core `util`, that is the missed-
    parallelism signature: one core saturated while the other N-1 idle. This is checked before the
    wait-bound test, because a single pegged thread on a 16-core box still yields low overall util
    yet is emphatically not wait-bound -- it is serialized CPU work that could be parallelized.
    """
    if wall_ms < 150:
        return "trivial"
    if busiest_frac >= 0.65 and util < 0.5:
        return f"SERIALIZED 1-thread ({busiest_frac*100:.0f}% of one core, rest idle) — PARALLELIZE"
    if util > 0.5:
        return "CPU-parallel (good)"
    if util < 0.15 and busiest_frac < 0.3:
        return "WAIT-BOUND (I/O / sleep / network)"
    return "mixed CPU/wait"


def build_report(run_dir, header, milestones, intervals, names, ncpu, end_ms):
    lines = []
    lines.append(f"# Boot profile — {run_dir.name}\n")
    lines.append(f"- cores (ncpu): **{ncpu}**")
    lines.append(f"- profiler samples interval: {header.get('interval_ms','?')}ms, RIP={header.get('rip')}")
    lines.append(f"- total observed boot window: **{fmt_ms(end_ms)}**\n")

    lines.append("## Milestone timeline\n")
    lines.append("| milestone | t (+ms) | wall | Δ from prev |")
    lines.append("|---|--:|--:|--:|")
    prev = None
    for label, ms in milestones:
        d = "" if prev is None else fmt_ms(ms - prev)
        lines.append(f"| {label} | {ms} | {fmt_ms(ms)} | {d} |")
        prev = ms
    lines.append("")

    lines.append("## Per-phase CPU attribution\n")
    lines.append("| phase | wall | util (all cores) | busiest 1 thread | peak active | verdict | top threads (CPU ms) |")
    lines.append("|---|--:|--:|--:|--:|---|---|")
    wins = phase_windows(milestones, end_ms)
    phase_rows = []
    for label, t0, t1 in wins:
        wall = t1 - t0
        segs = [iv for iv in intervals if iv["t1"] > t0 and iv["t0"] < t1]
        if not segs:
            continue
        total_cpu = 0.0
        total_dt = 0.0
        per_tid = {}
        peak_active = 0
        for iv in segs:
            total_dt += iv["dt"]
            active = 0
            for tid, cms in iv["cpu"].items():
                total_cpu += cms
                per_tid[tid] = per_tid.get(tid, 0.0) + cms
                if cms >= CPU_ACTIVE_MS_THRESH:
                    active += 1
            peak_active = max(peak_active, active)
        util = total_cpu / (total_dt * ncpu) if total_dt and ncpu else 0.0
        top = sorted(per_tid.items(), key=lambda kv: -kv[1])[:4]
        top_s = ", ".join(f"{names.get(tid, tid)}={v:.0f}" for tid, v in top)
        busiest_frac = (top[0][1] / wall) if (top and wall) else 0.0
        v = verdict(util, peak_active, wall, busiest_frac)
        busiest_disp = "—" if wall < 150 else f"{busiest_frac*100:.0f}%"
        lines.append(f"| {label} | {fmt_ms(wall)} | {util*100:.0f}% | {busiest_disp} | {peak_active} | {v} | {top_s} |")
        phase_rows.append((label, t0, t1, util, peak_active, v))
    lines.append("")
    return "\n".join(lines), phase_rows


def svg_timeline(path, milestones, intervals, names, ncpu, end_ms):
    W, H = 1400, 720
    left, right, top = 220, 40, 40
    plot_w = W - left - right
    def x(ms):
        return left + plot_w * (ms / end_ms if end_ms else 0)

    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" font-family="monospace" font-size="11">']
    parts.append(f'<rect width="{W}" height="{H}" fill="#0c0c12"/>')

    # Time axis ticks every 5s
    sec = 5000
    t = 0
    while t <= end_ms:
        xx = x(t)
        parts.append(f'<line x1="{xx:.1f}" y1="{top}" x2="{xx:.1f}" y2="{H-30}" stroke="#222"/>')
        parts.append(f'<text x="{xx:.1f}" y="{H-14}" fill="#888" text-anchor="middle">{t//1000}s</text>')
        t += sec

    # --- Waterfall band (phases) ---
    wf_y, wf_h = top, 150
    colors = ["#4e79a7", "#f28e2b", "#59a14f", "#e15759", "#b07aa1", "#76b7b2", "#edc948", "#ff9da7", "#9c755f", "#bab0ac"]
    wins = []
    for i, (label, ms) in enumerate(milestones):
        t1 = milestones[i + 1][1] if i + 1 < len(milestones) else end_ms
        wins.append((label, ms, t1))
    row_h = max(12, wf_h // max(1, len(wins)))
    for i, (label, t0, t1) in enumerate(wins):
        yy = wf_y + i * row_h
        c = colors[i % len(colors)]
        parts.append(f'<rect x="{x(t0):.1f}" y="{yy}" width="{max(1,x(t1)-x(t0)):.1f}" height="{row_h-2}" fill="{c}" opacity="0.85"/>')
        parts.append(f'<text x="6" y="{yy+row_h-5}" fill="#ddd">{label[:30]}</text>')
        parts.append(f'<text x="{x(t0)+3:.1f}" y="{yy+row_h-5}" fill="#000">{(t1-t0)/1000:.1f}s</text>')

    # --- Utilization + active-thread lines ---
    ut_y, ut_h = wf_y + wf_h + 30, 180
    parts.append(f'<text x="6" y="{ut_y-6}" fill="#aaa">CPU util (all {ncpu} cores) = white, active-thread count = green</text>')
    parts.append(f'<rect x="{left}" y="{ut_y}" width="{plot_w}" height="{ut_h}" fill="#111" stroke="#333"/>')
    # util polyline (0..1)
    pu = []
    pa = []
    max_active = max((sum(1 for c in iv["cpu"].values() if c >= CPU_ACTIVE_MS_THRESH) for iv in intervals), default=1)
    for iv in intervals:
        mid = (iv["t0"] + iv["t1"]) / 2
        cpu = sum(iv["cpu"].values())
        util = cpu / (iv["dt"] * ncpu) if iv["dt"] and ncpu else 0
        active = sum(1 for c in iv["cpu"].values() if c >= CPU_ACTIVE_MS_THRESH)
        pu.append(f"{x(mid):.1f},{ut_y+ut_h-util*ut_h:.1f}")
        pa.append(f"{x(mid):.1f},{ut_y+ut_h-(active/max_active)*ut_h:.1f}")
    if pu:
        parts.append(f'<polyline points="{" ".join(pu)}" fill="none" stroke="#fff" stroke-width="1"/>')
        parts.append(f'<polyline points="{" ".join(pa)}" fill="none" stroke="#59f759" stroke-width="1"/>')
    parts.append(f'<text x="{left-4}" y="{ut_y+10}" fill="#fff" text-anchor="end">100%</text>')
    parts.append(f'<text x="{left-4}" y="{ut_y+ut_h}" fill="#fff" text-anchor="end">0</text>')
    parts.append(f'<text x="{left-4}" y="{ut_y+12}" fill="#59f759" text-anchor="end" dy="12">{max_active}thr</text>')

    # --- Per-thread heat (top K by total CPU) ---
    totals = {}
    for iv in intervals:
        for tid, c in iv["cpu"].items():
            totals[tid] = totals.get(tid, 0.0) + c
    topk = [tid for tid, _ in sorted(totals.items(), key=lambda kv: -kv[1])[:14]]
    ht_y = ut_y + ut_h + 30
    rh = 18
    parts.append(f'<text x="6" y="{ht_y-6}" fill="#aaa">per-thread CPU heat (top {len(topk)} threads)</text>')
    for r, tid in enumerate(topk):
        yy = ht_y + r * rh
        label = str(names.get(tid, tid))[:26]
        parts.append(f'<text x="6" y="{yy+rh-5}" fill="#ccc">{label}</text>')
        for iv in intervals:
            c = iv["cpu"].get(tid, 0.0)
            frac = min(1.0, c / max(1e-6, iv["dt"]))  # 1.0 == thread pegged the whole interval
            if frac <= 0.01:
                continue
            inten = int(40 + frac * 215)
            parts.append(f'<rect x="{x(iv["t0"]):.1f}" y="{yy}" width="{max(1,x(iv["t1"])-x(iv["t0"])):.1f}" height="{rh-2}" fill="rgb({inten},{int(inten*0.55)},40)"/>')
    parts.append("</svg>")
    Path(path).write_text("\n".join(parts), encoding="utf-8")


def busiest_thread(ticks) -> int:
    """The thread that burned the most CPU over the whole file: the game's main thread."""
    prev, cpu = {}, collections.Counter()
    for o in ticks:
        for t in o.get("t", []):
            c = t.get("k", 0) + t.get("u", 0)
            if t["id"] in prev and c >= prev[t["id"]]:
                cpu[t["id"]] += c - prev[t["id"]]
            prev[t["id"]] = c
    return cpu.most_common(1)[0][0]


def stacks(ticks, t0: int, t1: int) -> int:
    """Rank the main thread's stack-scan addresses in [t0, t1] ms by how many samples hold them."""
    main = busiest_thread(ticks)
    frame_hits = collections.Counter()   # address -> # samples containing it
    n = 0
    for o in ticks:
        if not (t0 <= o["ms"] <= t1):
            continue
        for t in o.get("t", []):
            if t["id"] != main:
                continue
            stk = t.get("stk")
            if not stk:
                continue
            n += 1
            for a in dict.fromkeys(stk):  # dedupe within a sample, keep order (inner->outer)
                frame_hits[a] += 1
    print(f"main tid={main}, samples-with-stack in [{t0},{t1}]ms = {n}")
    print("top frames by sample-frequency (deobf VA  count  pct):")
    for a, c in frame_hits.most_common(35):
        print(f"  0x{a:x}  {c}  {100*c/max(1,n):.0f}%")
    return 0


DEFAULT_DLL_SIZE = 0x400000


def attribute(dll_base, header, ticks, lo_ms=0, hi_ms=10**9, dll_size=DEFAULT_DLL_SIZE) -> int:
    """Per-thread self and inclusive ticks under our DLL, the hottest in-DLL rvas, and buckets."""
    if not dll_base:
        print("no build banner with base= in this file")
        return 1
    interval = int(header.get("interval_ms", 25))
    print(f"dll_base=0x{dll_base:x} size=0x{dll_size:x} interval={interval}ms ncpu={header.get('ncpu')}")

    def in_dll(addr: int) -> bool:
        return dll_base <= addr < dll_base + dll_size

    self_rva: Counter = Counter()
    thread_self: Counter = Counter()
    thread_incl: Counter = Counter()
    thread_total: Counter = Counter()
    names: dict[int, str] = {}
    first_ms = last_ms = None
    n_ticks = 0

    for tick in ticks:
        ms = tick["ms"]
        if ms < lo_ms or ms > hi_ms:
            continue
        if first_ms is None:
            first_ms = ms
        last_ms = ms
        n_ticks += 1
        for thread in tick.get("t", []):
            tid = thread["id"]
            if "n" in thread:
                names[tid] = thread["n"]
            thread_total[tid] += 1
            rip = thread.get("rip", 0)
            stack = thread.get("stk", [])
            hit_self = in_dll(rip)
            if hit_self:
                thread_self[tid] += 1
                self_rva[(tid, rip - dll_base)] += 1
            if hit_self or any(in_dll(frame) for frame in stack):
                thread_incl[tid] += 1

    if first_ms is None:
        print("no ticks in window")
        return 1
    span = (last_ms - first_ms) / 1000.0
    print(f"window {first_ms}..{last_ms} ms ({span:.2f}s), {n_ticks} ticks")
    print()
    print(f"{'tid':>6} {'name':<32} {'ticks':>6} {'self':>6} {'incl':>6} {'incl s':>8}")
    for tid, total in thread_total.most_common():
        if thread_self[tid] == 0 and thread_incl[tid] == 0:
            continue
        incl = thread_incl[tid]
        print(
            f"{tid:>6} {names.get(tid, ''):<32} {total:>6} "
            f"{thread_self[tid]:>6} {incl:>6} {incl * interval / 1000:>8.2f}"
        )
    print()
    print("top in-DLL rvas:")
    for (tid, rva), count in self_rva.most_common(30):
        print(f"  tid {tid:<6} 0x{rva:<8x} {count:>4} ticks ({count * interval / 1000:.2f}s)")
    print()
    print(buckets(ticks, dll_base, dll_size, header, lo_ms, hi_ms))
    return 0


# The game's own image, so a rip can be called "in the game" rather than merely "not in our dll".
# Its base is in the header; the span is the largest `.text`+data extent Elden Ring 1.17 occupies.
GAME_IMAGE_SPAN = 0x4000000


def buckets(ticks, dll_base, dll_size, header, lo_ms, hi_ms, width_ms=500):
    """Per-bucket picture of what the game's main thread was doing, and whether it was doing it.

    The column that decides a load-time question is `cpu%`: jiffies the main thread actually burned
    over the bucket's wall time. A thread pegged near one core is working, and a slower load under
    our dll means more work. A thread at a fraction of a core is waiting -- on a fence, a present,
    an io completion -- and then the load is paced by something other than instructions, which no
    amount of making our code cheaper will move. The module split says where the working half went.
    """
    game_base = int(header.get("module_base", 0))
    rows = ["  ms       cpu%   game  ourdll  other   (main-thread rip, ticks per bucket)"]
    main_tid = None
    by_bucket: dict[int, list] = {}
    clusters: Counter = Counter()
    for tick in ticks:
        ms = tick["ms"]
        if ms < lo_ms or ms > hi_ms:
            continue
        threads = tick.get("t", [])
        if not threads:
            continue
        if main_tid is None:
            main_tid = threads[0]["id"]
        main = next((t for t in threads if t["id"] == main_tid), None)
        if main is None:
            continue
        by_bucket.setdefault(ms // width_ms, []).append((ms, main))
        rip = main.get("rip", 0)
        in_game = game_base <= rip < game_base + GAME_IMAGE_SPAN
        in_dll = dll_base <= rip < dll_base + dll_size
        if rip and not in_game and not in_dll:
            # 1 MB buckets: coarse enough that one module's hot code lands together, fine enough
            # that two adjacent modules do not merge into one meaningless total.
            clusters[rip >> 20] += 1
    for bucket in sorted(by_bucket):
        entries = by_bucket[bucket]
        first_ms, first = entries[0]
        last_ms, last = entries[-1]
        jiffies = (last.get("u", 0) + last.get("k", 0)) - (first.get("u", 0) + first.get("k", 0))
        # Windows thread times are 100ns units, so one fully busy core is 10,000,000 per second.
        span_s = max((last_ms - first_ms) / 1000.0, 0.001)
        cpu_pct = jiffies / 1e7 / span_s * 100.0
        rips = [e.get("rip", 0) for _, e in entries]
        in_game = sum(1 for r in rips if game_base <= r < game_base + GAME_IMAGE_SPAN)
        in_dll = sum(1 for r in rips if dll_base <= r < dll_base + dll_size)
        rows.append(
            f"  {bucket * width_ms:<7} {cpu_pct:>5.0f}  {in_game:>5}  {in_dll:>6}  "
            f"{len(entries) - in_game - in_dll:>5}"
        )
    rows.append("")
    rows.append("main-thread rips outside the game image and outside our dll, by 1MB region:")
    for page, count in clusters.most_common(12):
        rows.append(f"  0x{page << 20:012x}  {count:>5} ticks")
    return "\n".join(rows)


def selftest() -> int:
    """One synthetic run dir: a banner, a header, two threads, a log; every mode reads it."""
    import contextlib
    import io

    base = 0x7FF000000000
    with tempfile.TemporaryDirectory() as tmp:
        run = Path(tmp)
        lines = [f"build git=test base=0x{base:x}",
                 json.dumps({"kind": "header", "ncpu": 4, "interval_ms": 25, "rip": True,
                             "module_base": 0x140000000})]
        for i in range(8):
            ms = i * 100
            lines.append(json.dumps({"ms": ms, "t": [
                # Main thread: busy, in our DLL on even ticks, its stack always through 0x1400a0000.
                {"id": 1, "n": "main", "k": 0, "u": i * 900_000, "rip": base + 0x1234 if i % 2 == 0 else 0x140001000,
                 "stk": [0x140050000 + i, 0x1400a0000]},
                {"id": 2, "n": "worker", "k": 0, "u": i * 10_000, "rip": 0x140002000, "stk": []},
            ]}))
        (run / PROFILE_NAME).write_text("\n".join(lines) + "\n", encoding="utf-8")
        (run / "er-quickload-autoload-debug.log").write_text(
            "[+0ms] safe_input hook ExitProcess\n[+300ms] boot-phase: first_game_frame\n", encoding="utf-8")

        dll_base, header, ticks = load_profile(run / PROFILE_NAME)
        assert dll_base == base and header["ncpu"] == 4 and len(ticks) == 8, (dll_base, header, len(ticks))
        header2, samples = parse_profile(run / PROFILE_NAME)
        assert header2 == header and samples[1]["t"][1][2] == 900_000

        # stacks: the persistent ancestor is in every main-thread sample of the window.
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            assert stacks(ticks, 0, 700) == 0
        text = out.getvalue()
        assert "main tid=1, samples-with-stack in [0,700]ms = 8" in text, text
        assert "0x1400a0000  8  100%" in text, text

        # attribute: four of eight main ticks are self time, all four in the same rva.
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            assert attribute(dll_base, header, ticks) == 0
        text = out.getvalue()
        assert "     1 main                                  8      4      4     0.10" in text, text
        assert "0x1234        4 ticks" in text, text
        with contextlib.redirect_stdout(io.StringIO()):
            assert attribute(0, header, ticks) == 1

        # render: the report names both milestones and writes both files.
        with contextlib.redirect_stdout(io.StringIO()):
            assert render(run) == 0
        report = (run / "boot-profile-report.md").read_text(encoding="utf-8")
        assert "| first_game_frame | 300 |" in report, report
        assert (run / "boot-profile-timeline.svg").read_text(encoding="utf-8").startswith("<svg")
    print("selftest ok")
    return 0


def profile_path(target: Path) -> Path:
    return target / PROFILE_NAME if target.is_dir() else target


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("target", nargs="?", type=Path, help="run dir (or, for --stacks/--attribute, a profile jsonl)")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--stacks", nargs=2, type=int, metavar=("T0", "T1"))
    group.add_argument("--attribute", nargs="*", metavar="LO_MS HI_MS DLL_SIZE")
    group.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    if args.selftest:
        return selftest()
    if args.target is None:
        parser.error("give a run dir, or --selftest")
    if args.stacks:
        _, _, ticks = load_profile(profile_path(args.target))
        return stacks(ticks, *args.stacks)
    if args.attribute is not None:
        if len(args.attribute) > 3:
            parser.error("--attribute takes at most LO_MS HI_MS DLL_SIZE")
        bounds = [int(v) for v in args.attribute[:2]]
        dll_size = int(args.attribute[2], 0) if len(args.attribute) > 2 else DEFAULT_DLL_SIZE
        dll_base, header, ticks = load_profile(profile_path(args.target))
        return attribute(dll_base, header, ticks, *bounds, dll_size=dll_size)
    return render(args.target)


def render(run_dir: Path) -> int:
    log = parse_log(run_dir / "er-quickload-autoload-debug.log")
    header, samples = parse_profile(run_dir / PROFILE_NAME)
    if not samples:
        print(f"no profiler samples in {run_dir}/{PROFILE_NAME}", file=sys.stderr)
    milestones = extract_milestones(log)
    ncpu = int(header.get("ncpu") or 1)
    end_ms = max(
        (samples[-1]["ms"] if samples else 0),
        (milestones[-1][1] if milestones else 0),
        (log[-1][0] if log else 0),
    )
    intervals = cpu_intervals(samples)
    names = thread_names(samples)

    report, _ = build_report(run_dir, header, milestones, intervals, names, ncpu, end_ms)
    (run_dir / "boot-profile-report.md").write_text(report, encoding="utf-8")
    if intervals or milestones:
        svg_timeline(run_dir / "boot-profile-timeline.svg", milestones, intervals, names, ncpu, end_ms)
    print(report)
    print(f"\nwrote: {run_dir/'boot-profile-report.md'}")
    print(f"wrote: {run_dir/'boot-profile-timeline.svg'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
