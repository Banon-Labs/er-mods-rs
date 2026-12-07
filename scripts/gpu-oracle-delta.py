#!/usr/bin/env python3
"""Per-load frame-time readings from a telemetry timeseries (goal docs/goals/switch-reload-framerate-parity-acceptance.md).

The default mode is the §3/§4 measurement:

  §3.1 steady-state window W(epoch) = samples from T+10s to T+30s after that epoch first reaches
       world-stable (oracle_player_present and oracle_play_time_live truthy for >=3 consecutive
       samples). T is the t_ms of that first world-stable sample.
  §3.2 frame_ms(epoch) = median over W of 1000/oracle_fps  (cross-checked vs qpc_delta_us/1000 and
       the DLL's own oracle_frame_ms).
  §3.3 gpu_frame_us(epoch) = median over W of oracle_gpu_frame_us (the injected D3D12 timestamp pair;
       0s dropped as pre-production). Prints samples/state so a 0 is attributable.
  §4.1 D_frame  = frame_ms(reload epoch)     - frame_ms(first-load epoch)
  §4.2 D_gpu    = gpu_frame_us(reload epoch)  - gpu_frame_us(first-load epoch)   (reported in ms)

The confound-controlled cross-run quantity is Delta = D_mod - D_van; run this on the mod run and the
vanilla run and subtract (this script reports each run's D; a --van <D_frame_ms> arg does the subtraction).

AC-1 (oracle valid, §3.3): across the run's distinct fps levels (epochs), gpu_frame_us must move
MONOTONICALLY opposite to oracle_fps -- printed as the monotonicity check.

`--components` decomposes each load's movable window into the frame budget

    frame_ms  ==  game_task_us + build_driver_us + composite_us + present_call_us + residual

where `residual` (frame_ms minus the measured CPU components) is the flip/vsync/GPU-wait portion,
then prints each reload's change against load1: a CPU component that balloons is product per-frame
CPU work, a residual that balloons is present-stack / GPU / DXGI-side. `--settle N` (default 60)
drops each window's first N movable frames so the transient asset streaming does not mask the
persistent component.

`--periods` reads a vanilla run with no load epoch: it splits the in-world periods on the play_time
plateau of a System->Quit->Continue reload (play_time is cumulative per character, so it pauses
while the world is torn down instead of resetting) and compares the game frame rate of period 0
(boot-continue) with period 1 (the reload). It takes a run's artifact directory as well as a file.

Usage:
  python3 scripts/gpu-oracle-delta.py <telemetry-timeseries.jsonl> [--first-epoch N] [--reload-epoch M]
  python3 scripts/gpu-oracle-delta.py <mod.jsonl> --van-dframe 1.23 --van-dgpu 1.10   # cross-run Delta
  python3 scripts/gpu-oracle-delta.py <telemetry-timeseries.jsonl> --components [--settle N]
  python3 scripts/gpu-oracle-delta.py <artifact-dir-or-jsonl> --periods
"""
from __future__ import annotations

import argparse
import statistics as st
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import oracle_common  # noqa: E402

WORLD_STABLE_CONSEC = 3  # §3.1: player_present and play_time_live for >=3 consecutive samples
W_START_MS = 10_000  # §3.1: window starts T+10s
W_END_MS = 30_000  # §3.1: window ends T+30s


def _f(v):
    try:
        return float(v)
    except (TypeError, ValueError):
        return None


def _truthy(v) -> bool:
    return v in (1, True, "1", "true", "True") or (isinstance(v, (int, float)) and v != 0)


def _summ(xs):
    xs = [x for x in xs if x is not None]
    if not xs:
        return None
    return {
        "n": len(xs),
        "median": st.median(xs),
        "mean": sum(xs) / len(xs),
        "sd": (st.pstdev(xs) if len(xs) > 1 else 0.0),
        "min": min(xs),
        "max": max(xs),
    }


def load_rows(path: Path) -> list[dict]:
    return oracle_common.read_jsonl(path)


def world_stable_t(epoch_rows: list[dict]):
    """t_ms of the first sample after which player_present and play_time_live are truthy for
    WORLD_STABLE_CONSEC consecutive samples; None if never reached."""
    consec = 0
    for r in epoch_rows:
        stable = _truthy(r.get("oracle_player_present")) and _truthy(
            r.get("oracle_play_time_live")
        )
        if stable:
            consec += 1
            if consec >= WORLD_STABLE_CONSEC:
                # T = the first of the consecutive run
                idx = epoch_rows.index(r) - (WORLD_STABLE_CONSEC - 1)
                return _f(epoch_rows[max(0, idx)].get("t_ms"))
        else:
            consec = 0
    return None


def window_rows(epoch_rows: list[dict], t0: float) -> list[dict]:
    lo, hi = t0 + W_START_MS, t0 + W_END_MS
    return [r for r in epoch_rows if (_f(r.get("t_ms")) or -1) >= lo and (_f(r.get("t_ms")) or -1) <= hi]


def epoch_metrics(win: list[dict]) -> dict:
    fps = _summ([_f(r.get("oracle_fps")) for r in win])
    frame_ms = _summ([1000.0 / f for r in win if (f := _f(r.get("oracle_fps"))) and f > 0])
    frame_ms_dll = _summ([_f(r.get("oracle_frame_ms")) for r in win])
    qpc_ms = _summ([q / 1000.0 for r in win if (q := _f(r.get("oracle_present_qpc_delta_us")))])
    gpu_us = _summ([g for r in win if (g := _f(r.get("oracle_gpu_frame_us")))])  # drops 0s
    gpu_samp = max([_f(r.get("oracle_gpu_frame_samples")) or 0 for r in win], default=0)
    gpu_state = max([_f(r.get("oracle_gpu_frame_state")) or 0 for r in win], default=0)
    return dict(
        fps=fps,
        frame_ms=frame_ms,
        frame_ms_dll=frame_ms_dll,
        qpc_ms=qpc_ms,
        gpu_us=gpu_us,
        gpu_samples=gpu_samp,
        gpu_state=gpu_state,
        n=len(win),
    )


def fmt(s, unit="", scale=1.0):
    if not s:
        return "n/a"
    return f"med={s['median']*scale:.3f}{unit} sd={s['sd']*scale:.3f} n={s['n']}"


def delta(args) -> int:
    rows = load_rows(args.timeseries)
    if not rows:
        print(f"no rows in {args.timeseries}")
        return 1
    epochs = sorted({int(_f(r.get("oracle_current_load_epoch")) or 0) for r in rows})
    print(f"file: {args.timeseries}")
    print(f"rows: {len(rows)}   epochs: {epochs}   window: T+{W_START_MS//1000}s..T+{W_END_MS//1000}s\n")

    per = {}
    for ep in epochs:
        er = [r for r in rows if int(_f(r.get("oracle_current_load_epoch")) or 0) == ep]
        t0 = world_stable_t(er)
        if t0 is None:
            print(f"== epoch {ep} (load{ep+1}): NEVER world-stable (no player_present+play_time_live x{WORLD_STABLE_CONSEC}) ==\n")
            per[ep] = None
            continue
        win = window_rows(er, t0)
        m = epoch_metrics(win)
        per[ep] = m
        print(f"== epoch {ep} (load{ep+1}): world-stable @ t={t0/1000:.1f}s, W has {m['n']} samples ==")
        print(f"   fps        {fmt(m['fps'])}")
        print(f"   frame_ms   {fmt(m['frame_ms'],'ms')}   (dll_frame_ms {fmt(m['frame_ms_dll'],'ms')}; qpc {fmt(m['qpc_ms'],'ms')})")
        if m["gpu_us"]:
            print(f"   gpu_frame  {fmt(m['gpu_us'],'ms',0.001)}   samples={int(m['gpu_samples'])} state={int(m['gpu_state'])}")
        else:
            print(f"   gpu_frame  NO samples (state={int(m['gpu_state'])} samples={int(m['gpu_samples'])}) -- oracle not live in W")
        print()

    # AC-1 monotonicity: gpu_frame_us should move opposite to fps across epochs with data.
    pts = [
        (m["fps"]["median"], m["gpu_us"]["median"])
        for ep in epochs
        if (m := per.get(ep)) and m["fps"] and m["gpu_us"]
    ]
    print("== AC-1 monotonicity (gpu_frame_us vs fps, need opposite trend) ==")
    if len(pts) >= 2:
        pts_by_fps = sorted(pts, key=lambda p: p[0])
        gpus = [g for _, g in pts_by_fps]
        mono = all(gpus[i] >= gpus[i + 1] for i in range(len(gpus) - 1))
        for f, g in pts_by_fps:
            print(f"   fps={f:6.1f} -> gpu_frame={g/1000:.3f}ms")
        print(f"   MONOTONIC-OPPOSITE: {'PASS' if mono else 'FAIL'} ({len(pts)} fps levels)")
    else:
        print(f"   insufficient data ({len(pts)} usable epochs; need >=2, ideally >=3)")
    print()

    # §4 within-run D
    fe = args.first_epoch if args.first_epoch is not None else epochs[0]
    re_ = args.reload_epoch if args.reload_epoch is not None else epochs[-1]
    a, b = per.get(fe), per.get(re_)
    print(f"== §4 within-run D (reload epoch {re_} minus first-load epoch {fe}) ==")
    if a and b and a["frame_ms"] and b["frame_ms"]:
        d_frame = b["frame_ms"]["median"] - a["frame_ms"]["median"]
        print(f"   D_frame_ms = {b['frame_ms']['median']:.3f} - {a['frame_ms']['median']:.3f} = {d_frame:+.3f} ms")
        d_gpu = None
        if a["gpu_us"] and b["gpu_us"]:
            d_gpu = (b["gpu_us"]["median"] - a["gpu_us"]["median"]) / 1000.0
            print(f"   D_gpu_ms   = {b['gpu_us']['median']/1000:.3f} - {a['gpu_us']['median']/1000:.3f} = {d_gpu:+.3f} ms")
        else:
            print("   D_gpu_ms   = n/a (gpu oracle not live in one/both epochs)")
        if args.van_dframe is not None:
            delta = d_frame - args.van_dframe
            print(f"\n   §4 Delta_frame = D_mod - D_van = {d_frame:+.3f} - ({args.van_dframe:+.3f}) = {delta:+.3f} ms")
            print(f"   AC-2 (|Delta| > max(0.10ms, 2sigma)) => REAL divergence; else confound artifact.")
        if args.van_dgpu is not None and d_gpu is not None:
            print(f"   §4 Delta_gpu   = {d_gpu:+.3f} - ({args.van_dgpu:+.3f}) = {d_gpu - args.van_dgpu:+.3f} ms")
    else:
        print("   n/a (an epoch never reached world-stable)")
    return 0


# --- --components: the frame budget of each load's movable window ---------------------------------

# per-frame CPU components (microseconds) that sum under frame_ms
COMPONENTS_US = [
    "oracle_game_task_us",
    "oracle_build_driver_us",
    "oracle_composite_us",
    "oracle_present_call_us",
]
CONTEXT = [
    "oracle_flip_mode_current",
    "oracle_flip_fixed_spf",
    "oracle_flip_dynamic_active",
    "oracle_flip_dynamic_fps_lock",
    "oracle_flip_vsync_interval",
    "oracle_now_loading",
]


def _movable(v) -> bool:
    """oracle_can_move as the components view has always read it: a true value, not any nonzero."""
    return v in (1, True, "1", "true", "True")


def _stats(xs):
    xs = [x for x in xs if x is not None]
    if not xs:
        return None
    return {
        "n": len(xs),
        "mean": st.mean(xs),
        "median": st.median(xs),
        "p95": sorted(xs)[min(len(xs) - 1, int(len(xs) * 0.95))],
        "max": max(xs),
    }


def components(path: Path, settle: int) -> int:
    rows = load_rows(path)

    epochs = sorted({int(_f(r.get("oracle_current_load_epoch")) or 0) for r in rows})
    print(f"file: {path}")
    print(f"rows: {len(rows)}   epochs (loads): {epochs}   settle-drop: {settle} frames\n")

    per_epoch = {}
    for ep in epochs:
        mov = [
            r
            for r in rows
            if int(_f(r.get("oracle_current_load_epoch")) or 0) == ep
            and _movable(r.get("oracle_can_move"))
        ]
        settled = mov[settle:] if len(mov) > settle else mov
        per_epoch[ep] = (mov, settled)

        if not mov:
            print(f"== load{ep+1} (epoch {ep}): NO movable frames ==\n")
            continue

        frame_ms = _stats([_f(r.get("oracle_frame_ms")) for r in settled])
        fps = _stats([_f(r.get("oracle_fps")) for r in settled])
        comps = {k: _stats([_f(r.get(k)) for r in settled]) for k in COMPONENTS_US}
        # residual per frame = frame_ms - sum(components in ms)
        resid = []
        for r in settled:
            fm = _f(r.get("oracle_frame_ms"))
            if fm is None:
                continue
            csum = sum((_f(r.get(k)) or 0.0) for k in COMPONENTS_US) / 1000.0
            resid.append(fm - csum)
        resid_s = _stats(resid)

        print(f"== load{ep+1} (epoch {ep}): movable={len(mov)} settled={len(settled)} ==")
        if fps:
            print(f"   fps        mean={fps['mean']:6.1f} median={fps['median']:6.1f} min-p5~max n={fps['n']}")
        if frame_ms:
            print(f"   frame_ms   mean={frame_ms['mean']:6.2f} median={frame_ms['median']:6.2f} p95={frame_ms['p95']:6.2f} max={frame_ms['max']:6.2f}")
        print("   --- CPU components (ms) ---")
        for k in COMPONENTS_US:
            s = comps[k]
            if s:
                print(f"   {k[7:]:18s} mean={s['mean']/1000:7.3f} median={s['median']/1000:7.3f} p95={s['p95']/1000:7.3f} max={s['max']/1000:7.3f}")
        if resid_s:
            print(f"   {'residual(flip/gpu)':18s} mean={resid_s['mean']:7.3f} median={resid_s['median']:7.3f} p95={resid_s['p95']:7.3f} max={resid_s['max']:7.3f}")
        # present-cadence semaphores (2026-07-22): sync_interval = requested vblank interval
        # (3 => deliberate 20fps throttle); refresh_per_present = observed refreshes/present /100.
        si = Counter(r.get("oracle_present_sync_interval") for r in settled if r.get("oracle_present_sync_interval") is not None)
        rpp = _stats([_f(r.get("oracle_present_refresh_per_present_x100")) for r in settled])
        qpc = _stats([_f(r.get("oracle_present_qpc_delta_us")) for r in settled])
        if si or rpp or qpc:
            rpp_s = f"{rpp['median']/100:.2f}" if rpp else "n/a"
            qpc_s = f"{qpc['median']:.0f}us" if qpc else "n/a"
            print(f"   --- present cadence ---")
            print(f"   sync_interval(requested)={dict(si)}  refresh/present(observed)={rpp_s}  qpc_delta={qpc_s}")
        # GPU-busy per frame (goal §3.3 gpu_frame_us): injected D3D12 timestamp pair on the game
        # queue, excluding the vsync/present-wait. Splits the residual(flip/gpu) bucket:
        # gpu_frame ~= residual => render-bound; gpu_frame << residual => the residual is present-wait.
        # Drop 0s (pre-production frames). samples/state make an empty window attributable.
        gpu = _stats([_f(r.get("oracle_gpu_frame_us")) for r in settled if _f(r.get("oracle_gpu_frame_us"))])
        gpu_samp = settled[-1].get("oracle_gpu_frame_samples") if settled else None
        gpu_state = settled[-1].get("oracle_gpu_frame_state") if settled else None
        if gpu:
            print(f"   --- gpu-busy (D3D12 timestamp, excl. present-wait) ---")
            print(f"   gpu_frame  median={gpu['median']/1000:7.3f}ms p95={gpu['p95']/1000:7.3f}ms max={gpu['max']/1000:7.3f}ms n={gpu['n']} samples={gpu_samp} state={gpu_state}")
        else:
            print(f"   gpu-busy: NO samples (state={gpu_state} samples={gpu_samp}) -- oracle not live this window")
        # context (last value in window)
        ctx = {k: settled[-1].get(k) for k in CONTEXT if k in settled[-1]}
        print(f"   ctx: {ctx}\n")

    # delta table load1 -> loadN
    if len(epochs) > 1 and per_epoch.get(epochs[0], (None, None))[1]:
        base = per_epoch[epochs[0]][1]
        base_frame = _stats([_f(r.get("oracle_frame_ms")) for r in base])
        print("== DELTA vs load1 (median ms) ==")
        for ep in epochs[1:]:
            cur = per_epoch[ep][1]
            if not cur:
                print(f"   load{ep+1}: no settled frames")
                continue
            cur_frame = _stats([_f(r.get("oracle_frame_ms")) for r in cur])
            if not (base_frame and cur_frame):
                continue
            dframe = cur_frame["median"] - base_frame["median"]
            print(f"   load{ep+1}: frame_ms {base_frame['median']:.2f} -> {cur_frame['median']:.2f}  (+{dframe:.2f}ms)")
            # gpu_frame_us delta (goal §4.2): D = median(reload gpu_frame) - median(load1 gpu_frame), ms.
            # This is the render-cost component of dframe; the confound-controlled Δ = D_mod - D_van
            # (computed across two runs) attributes the reload divergence to GPU render vs present-wait.
            gb = _stats([_f(r.get("oracle_gpu_frame_us")) for r in base if _f(r.get("oracle_gpu_frame_us"))])
            gc = _stats([_f(r.get("oracle_gpu_frame_us")) for r in cur if _f(r.get("oracle_gpu_frame_us"))])
            if gb and gc:
                dg = (gc["median"] - gb["median"]) / 1000.0
                print(f"        {'gpu_frame(render)':18s} {gb['median']/1000:6.3f} -> {gc['median']/1000:6.3f}  ({'+' if dg>=0 else ''}{dg:.3f}ms)")
            else:
                print(f"        gpu_frame(render): base_samples={'y' if gb else 'n'} reload_samples={'y' if gc else 'n'} -- gpu oracle not live in one/both epochs")
            for k in COMPONENTS_US:
                b = _stats([_f(r.get(k)) for r in base])
                c = _stats([_f(r.get(k)) for r in cur])
                if b and c:
                    d = (c["median"] - b["median"]) / 1000.0
                    if abs(d) >= 0.05:
                        print(f"        {k[7:]:18s} {b['median']/1000:6.3f} -> {c['median']/1000:6.3f}  ({'+' if d>=0 else ''}{d:.3f}ms)")
            # residual delta
            def resid_of(rs):
                out = []
                for r in rs:
                    fm = _f(r.get("oracle_frame_ms"))
                    if fm is None:
                        continue
                    out.append(fm - sum((_f(r.get(k)) or 0.0) for k in COMPONENTS_US) / 1000.0)
                return _stats(out)
            rb, rc = resid_of(base), resid_of(cur)
            if rb and rc:
                print(f"        {'residual(flip/gpu)':18s} {rb['median']:6.3f} -> {rc['median']:6.3f}  ({'+' if rc['median']-rb['median']>=0 else ''}{rc['median']-rb['median']:.3f}ms)")
    return 0


# --- --periods: a vanilla run's in-world periods, split on the play_time plateau ---------------------

#: An artifact directory's timeseries, in the order the vanilla runs named it.
PERIOD_FILES = ("er-telemetry-timeseries.jsonl", "vanilla-timeseries.jsonl")
#: A run of this many consecutive non-rising play_time samples is a reload gap. The DLL writes every
#: 4th frame, so 8 samples ~= 32 frames of flat play_time while the frame counter keeps ticking.
PLATEAU_SAMPLES = 8


def fnum(v, d=-1.0):
    try:
        return float(v)
    except (TypeError, ValueError):
        return d


def play_time_periods(rows: list[dict]) -> list[list[dict]]:
    """Consecutive world-live samples (play_time advanced since the last sample), split wherever a
    run of >= PLATEAU_SAMPLES non-rising samples sits between two of them."""
    periods: list[list[dict]] = []
    cur: list[dict] = []
    last_pt = None
    flat_run = 0
    for r in rows:
        pt = fnum(r.get("oracle_play_time_ms"), -1)
        rising = last_pt is not None and pt > last_pt
        if rising:
            if flat_run >= PLATEAU_SAMPLES and cur:
                periods.append(cur)
                cur = []
            cur.append(r)
            flat_run = 0
        else:
            flat_run += 1
        last_pt = pt
    if cur:
        periods.append(cur)
    return periods


def periods(arg: str) -> int:
    path = oracle_common.resolve_timeseries(arg, PERIOD_FILES)
    rows = oracle_common.read_jsonl(path)
    print(f"# {path}  ({len(rows)} samples)")
    if not rows:
        print("no samples -- did the game write er-telemetry-standalone.json? (telemetry DLL loaded?)")
        return 1

    found = play_time_periods(rows)
    if not found:
        print("no world-live periods detected (play_time never advanced -- was the char in-world?).")
        # still dump the raw fps range for eyeballing
        fps_all = [fnum(r.get("fps")) for r in rows if fnum(r.get("fps")) > 0]
        if fps_all:
            print(f"raw fps over whole capture: mean={st.mean(fps_all):.0f} min={min(fps_all):.0f} max={max(fps_all):.0f} n={len(fps_all)}")
        return 0

    names = ["boot-continue (load1-equivalent)", "RELOAD (load2-equivalent)", "reload2", "reload3"]
    means = []
    for i, p in enumerate(found):
        fps = [fnum(r.get("fps")) for r in p if fnum(r.get("fps")) > 0]
        spf = [fnum(r.get("oracle_flip_fixed_spf")) for r in p if fnum(r.get("oracle_flip_fixed_spf")) > 0]
        t0, t1 = fnum(p[0].get("oracle_standalone_ticks")), fnum(p[-1].get("oracle_standalone_ticks"))
        label = names[i] if i < len(names) else f"period{i}"
        if fps:
            m = st.mean(fps)
            means.append(m)
            print(
                f"\n## period {i}: {label}   t={t0:.0f}..{t1:.0f}s  n={len(fps)}\n"
                f"   fps: mean={m:.0f} min={min(fps):.0f} max={max(fps):.0f}   "
                f"fixed_spf={st.mean(spf):.4f} (~{1 / st.mean(spf):.0f}fps target)"
                if spf
                else f"\n## period {i}: {label}   t={t0:.0f}..{t1:.0f}s  n={len(fps)}\n   fps: mean={m:.0f} min={min(fps):.0f} max={max(fps):.0f}"
            )
        else:
            print(f"\n## period {i}: {label}   t={t0:.0f}..{t1:.0f}s   (no fps samples)")

    if len(means) >= 2:
        boot, reload = means[0], means[1]
        ratio = 100 * reload / boot if boot > 0 else 0
        print(
            f"\n## VERDICT: boot={boot:.0f}fps  reload={reload:.0f}fps ({ratio:.0f}% of boot)\n"
            f"   -> reload ~= boot => OUR reload path causes the DLL-run slowdown (fixable).\n"
            f"   -> reload << boot (like the product's 20 vs 50) => INHERENT to game reloads in this env."
        )
    return 0


def selftest() -> int:
    failed = []

    def check(name: str, ok: bool) -> None:
        print(f"  {'ok  ' if ok else 'FAIL'} {name}")
        if not ok:
            failed.append(name)

    pt = [0, 1, 2, 3] + [3] * PLATEAU_SAMPLES + [4, 5]
    split = play_time_periods([{"oracle_play_time_ms": v} for v in pt])
    check("a play_time plateau of PLATEAU_SAMPLES splits the periods",
          [[r["oracle_play_time_ms"] for r in p] for p in split] == [[1, 2, 3], [4, 5]])
    short = [0, 1, 2] + [2] * (PLATEAU_SAMPLES - 1) + [3]
    check("a shorter plateau does not",
          [[r["oracle_play_time_ms"] for r in p] for p in play_time_periods([{"oracle_play_time_ms": v} for v in short])]
          == [[1, 2, 3]])
    check("can_move reads only a true value", _movable(True) and _movable("1") and not _movable(2))
    check("world-stable takes any nonzero number", _truthy(2) and not _truthy(0))
    rows = [{"t_ms": t * 1000, "oracle_player_present": 1, "oracle_play_time_live": t >= 2} for t in range(10)]
    check("world-stable T is the first of the consecutive run", world_stable_t(rows) == 2000.0)
    check("the steady window is T+10s..T+30s",
          [r["t_ms"] for r in window_rows([{"t_ms": t * 1000} for t in range(45)], 2000.0)] == [t * 1000 for t in range(12, 33)])
    check("the components p95 is the sorted 95th entry", _stats(list(range(1, 101)))["p95"] == 96)
    print(f"gpu-oracle-delta selftest: {'FAIL ' + ', '.join(failed) if failed else 'ok'}")
    return 1 if failed else 0


def main() -> int:
    if sys.argv[1:] == ["--selftest"]:
        return selftest()
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("timeseries")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--components", action="store_true",
                      help="decompose each load's movable window into CPU components and residual")
    mode.add_argument("--periods", action="store_true",
                      help="split a vanilla run on the play_time plateau instead of the load epoch")
    ap.add_argument("--settle", type=int, default=60, help="--components: drop first N movable frames per load")
    ap.add_argument("--first-epoch", type=int, default=None, help="first-load epoch (default: min)")
    ap.add_argument("--reload-epoch", type=int, default=None, help="reload epoch (default: max)")
    ap.add_argument("--van-dframe", type=float, default=None, help="vanilla D_frame_ms for cross-run Delta")
    ap.add_argument("--van-dgpu", type=float, default=None, help="vanilla D_gpu_ms for cross-run Delta")
    args = ap.parse_args()
    if args.periods:
        # The path as typed: periods() prints it, and a directory resolves to the run's timeseries.
        return periods(args.timeseries)
    args.timeseries = Path(args.timeseries)
    if args.components:
        return components(args.timeseries, args.settle)
    return delta(args)


if __name__ == "__main__":
    raise SystemExit(main())
