#!/usr/bin/env python3
"""Record the validated Elden Ring Hyprland window with wf-recorder.

Target-window-only recording helper for visual proof runs:
- waits for class=steam_app_1245620 to exist, be mapped, not hidden, and focused/topmost;
- never focuses, raises, floats, moves, or resizes the target;
- waits until the same address has stable natural geometry for several samples;
- records the exact validated live geometry;
- fails before starting wf-recorder if no stable target exists.

This deliberately does not trust preselected window sizes or hypr-window-placer
records. If the window never stabilizes, there is no recording request/result and
callers must not claim a visual run started.

`--until-exit` records a human-driven session instead, until the game exits:
- waits for the stable, focused, sane-geometry window (fail-closed), as above;
- records that exact geometry with wf-recorder at --fps (constant framerate, -D);
- stops the recording the moment no eldenring.exe process exists in /proc (the human quit),
  or at --max-seconds as a hard cap (the game is never touched; only the recording stops);
- then extracts every frame (native rate, -vsync 0) to <out_dir>/frames/ as JPEG q2
  (a multi-minute 60fps PNG dump would be tens of GB; the .mkv is kept for lossless re-extract);
- writes <out_dir>/drive-recording-result.json with the full outcome.
It is a diagnostic/evidence recorder only: it owns no game teardown and must not be used
as a run-stopping oracle.

    record-er-window-wf.py <artifact_dir> <seconds> <fps> [--stop-after-player-present ...]
    record-er-window-wf.py --until-exit <out_dir> [--fps 60] [--max-seconds 3600]
"""
from __future__ import annotations

import argparse
import json
import shutil
import signal
import subprocess
import sys
import time
import threading
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_run_lib  # noqa: E402 -- sibling module, found through the line above


def pause_for(seconds: float) -> None:
    threading.Event().wait(max(float(seconds), 0.0))

WINDOW_CLASS = "steam_app_1245620"


SUBPROCESS_TIMEOUT_SECONDS = 10


def run(args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(args, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=SUBPROCESS_TIMEOUT_SECONDS)


def hyprctl_path() -> str | None:
    return shutil.which("hyprctl")


def find_windows() -> list[dict[str, Any]]:
    hyprctl = hyprctl_path()
    if not hyprctl:
        return []
    try:
        clients = json.loads(run([hyprctl, "-j", "clients"]).stdout)
    except Exception:
        return []
    return [c for c in clients if isinstance(c, dict) and c.get("class") == WINDOW_CLASS]


def sane_window(w: dict[str, Any] | None) -> bool:
    if not w or w.get("mapped") is False or w.get("hidden") is True:
        return False
    at = w.get("at") or []
    size = w.get("size") or []
    if len(at) != 2 or len(size) != 2:
        return False
    try:
        x, y = int(at[0]), int(at[1])
        sx, sy = int(size[0]), int(size[1])
    except Exception:
        return False
    return x >= 0 and y >= 0 and sx >= 320 and sy >= 240


def summarize(w: dict[str, Any] | None) -> dict[str, Any] | None:
    if not w:
        return None
    return {k: w.get(k) for k in ("address", "class", "at", "size", "mapped", "hidden", "focusHistoryID", "fullscreen", "workspace", "monitor", "floating", "pid")}


def best_target() -> dict[str, Any] | None:
    windows = [w for w in find_windows() if sane_window(w)]
    if not windows:
        return None
    return sorted(windows, key=lambda w: w.get("focusHistoryID", 999999))[0]


def refetch(address: str) -> dict[str, Any] | None:
    for w in find_windows():
        if w.get("address") == address:
            return w
    return None


def wait_for_stable_window(timeout_s: float, samples: int, interval_s: float, require_focus: bool) -> tuple[dict[str, Any], dict[str, Any]]:
    deadline = time.time() + timeout_s
    last_key: tuple[Any, ...] | None = None
    stable_count = 0
    last_reason = "not started"
    attempts: list[dict[str, Any]] = []

    while time.time() < deadline:
        target = best_target()
        if not target:
            last_reason = "no sane mapped target window"
            attempts.append({"event": "no_sane_target"})
            pause_for(interval_s)
            continue

        address = str(target.get("address"))
        target = refetch(address) or target

        if not sane_window(target):
            last_reason = f"target became unsafe: {summarize(target)}"
            attempts.append({"event": "unsafe_target", "window": summarize(target)})
            stable_count = 0
            last_key = None
            pause_for(interval_s)
            continue

        if require_focus and target.get("focusHistoryID") != 0:
            last_reason = f"target not focused/topmost: focusHistoryID={target.get('focusHistoryID')}"
            attempts.append({"event": "not_focused", "window": summarize(target)})
            stable_count = 0
            last_key = None
            pause_for(interval_s)
            continue

        key = (target.get("address"), tuple(map(int, target.get("at") or [])), tuple(map(int, target.get("size") or [])))
        if key == last_key:
            stable_count += 1
        else:
            last_key = key
            stable_count = 1
        attempts.append({"event": "sample", "stable_count": stable_count, "window": summarize(target)})
        if stable_count >= samples:
            return target, {"attempts_tail": attempts[-32:], "stable_samples": stable_count}
        pause_for(interval_s)

    raise SystemExit(f"no stable focused ER window before recording: {last_reason}")


def telemetry_true(path: Path, key: str) -> bool:
    try:
        value = json.loads(path.read_text()).get(key)
    except Exception:
        return False
    return bool(value)


def record_until_exit(out_dir: Path, fps: float, window_timeout: float, max_seconds: float,
                      stop_grace: float) -> int:
    """The `--until-exit` recording: a human-driven session, stopped when the game exits."""
    wf = shutil.which("wf-recorder")
    ffmpeg = shutil.which("ffmpeg")
    if not wf or not ffmpeg:
        raise SystemExit("missing wf-recorder or ffmpeg")
    out_dir.mkdir(parents=True, exist_ok=True)

    w, proof = wait_for_stable_window(
        timeout_s=window_timeout, samples=8, interval_s=0.15, require_focus=True
    )
    at = list(map(int, w["at"]))
    size = list(map(int, w["size"]))
    geom = f"{at[0]},{at[1]} {size[0]}x{size[1]}"
    video = out_dir / f"wf-{fps:g}fps.mkv"
    (out_dir / "drive-recording-request.json").write_text(json.dumps({
        "window": summarize(w),
        "stability_proof": proof,
        "geometry": geom,
        "fps": fps,
        "max_seconds": max_seconds,
        "output": str(video),
    }, indent=2))

    # preset=ultrafast keeps 60fps 1440p-class encoding comfortably real-time on CPU;
    # stdout/stderr go to files, never pipes (a filled pipe would stall wf-recorder mid-drive).
    cmd = [wf, "-g", geom, "-r", f"{fps:g}", "-D", "-p", "preset=ultrafast", "-f", str(video)]
    with open(out_dir / "wf-recorder.out", "w") as out_f, \
         open(out_dir / "wf-recorder.err", "w") as err_f:
        proc = subprocess.Popen(cmd, stdout=out_f, stderr=err_f)
        start = time.time()
        stop_reason = "unknown"
        while True:
            pause_for(0.5)
            if proc.poll() is not None:
                stop_reason = "recorder_died"
                break
            if er_run_lib.game_pid() is None:
                stop_reason = "game_exited"
                break
            if time.time() - start >= max_seconds:
                stop_reason = "max_seconds_cap"
                break
        if proc.poll() is None:
            proc.send_signal(signal.SIGINT)
            try:
                proc.wait(stop_grace)
            except subprocess.TimeoutExpired:
                proc.terminate()
                try:
                    proc.wait(5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
    recorded_seconds = round(time.time() - start, 3)

    frames_dir = out_dir / "frames"
    frame_count = 0
    extract_rc: int | None = None
    if video.exists() and video.stat().st_size > 0:
        if frames_dir.exists():
            shutil.rmtree(frames_dir)
        frames_dir.mkdir(parents=True)
        extract = subprocess.run(
            [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-i", str(video),
             "-vsync", "0", "-qscale:v", "2", str(frames_dir / "frame-%06d.jpg")],
            text=True, capture_output=True, timeout=30,
        )
        extract_rc = extract.returncode
        if extract.stderr:
            (out_dir / "ffmpeg-extract.err").write_text(extract.stderr)
        frame_count = sum(1 for p in frames_dir.iterdir() if p.name.startswith("frame-"))

    result = {
        "stop_reason": stop_reason,
        "recorded_seconds": recorded_seconds,
        "wf_recorder_returncode": proc.returncode,
        "video": str(video),
        "video_bytes": video.stat().st_size if video.exists() else 0,
        "frames_dir": str(frames_dir),
        "frame_count": frame_count,
        "extract_returncode": extract_rc,
        "geometry": geom,
        "window": summarize(w),
    }
    (out_dir / "drive-recording-result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))
    ok = result["video_bytes"] > 0 and frame_count > 0 and stop_reason in ("game_exited", "max_seconds_cap")
    return 0 if ok else 1


def selftest() -> int:
    """Window checks on recorded clients, then `--until-exit` end to end against stand-in
    hyprctl, wf-recorder and ffmpeg in a temp dir, with the game reported gone (no compositor,
    no game, no recording)."""
    import os
    import stat
    import tempfile

    failures: list[str] = []

    def check(label: str, ok: bool) -> None:
        print(("  ok   " if ok else "  FAIL ") + label)
        if not ok:
            failures.append(label)

    good = {"class": WINDOW_CLASS, "address": "0xa", "at": [0, 0], "size": [1920, 1080],
            "mapped": True, "hidden": False, "focusHistoryID": 0}
    check("a mapped 1920x1080 window is sane", sane_window(good))
    check("a window under 320x240 is not", not sane_window(dict(good, size=[100, 100])))
    check("a hidden window is not", not sane_window(dict(good, hidden=True)))
    check("summarize keeps the address and drops unknown keys",
          summarize(dict(good, junk=1)) == {**{k: None for k in ("address", "class", "at", "size", "mapped",
                                            "hidden", "focusHistoryID", "fullscreen", "workspace",
                                            "monitor", "floating", "pid")},
                                            **{k: good[k] for k in good}})

    real_path = os.environ.get("PATH", "")
    real_game_pid = er_run_lib.game_pid
    with tempfile.TemporaryDirectory() as raw:
        root = Path(raw)
        bin_dir = root / "bin"
        bin_dir.mkdir()
        (root / "clients.json").write_text(json.dumps([good]), encoding="utf-8")
        tools = {
            "hyprctl": f'#!/bin/sh\ncat "{root}/clients.json"\n',
            "wf-recorder": '#!/bin/sh\nfor last; do :; done\nprintf MKV > "$last"\n'
                           'trap "exit 0" INT\nwhile :; do sleep 0.1; done\n',
            "ffmpeg": '#!/bin/sh\nfor last; do :; done\nprintf JPG > "$(printf "$last" 1)"\n',
        }
        for name, body in tools.items():
            path = bin_dir / name
            path.write_text(body, encoding="utf-8")
            path.chmod(path.stat().st_mode | stat.S_IXUSR)
        os.environ["PATH"] = f"{bin_dir}:/usr/bin:/bin"
        er_run_lib.game_pid = lambda: None
        try:
            out = root / "drive"
            rc = record_until_exit(out, fps=60.0, window_timeout=5.0, max_seconds=30.0, stop_grace=5.0)
            result = json.loads((out / "drive-recording-result.json").read_text(encoding="utf-8"))
            check("--until-exit stops when no eldenring.exe is left", result["stop_reason"] == "game_exited")
            check("--until-exit keeps the video and extracts its frames",
                  rc == 0 and result["video_bytes"] == 3 and result["frame_count"] == 1)
            request = json.loads((out / "drive-recording-request.json").read_text(encoding="utf-8"))
            check("--until-exit records the validated geometry", request["geometry"] == "0,0 1920x1080")
        finally:
            er_run_lib.game_pid = real_game_pid
            os.environ["PATH"] = real_path
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main() -> int:
    if sys.argv[1:] == ["--selftest"]:
        return selftest()
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("artifact_dir", type=Path)
    parser.add_argument("seconds", type=float, nargs="?",
                        help="maximum recording duration after the stable ER window is found (not with --until-exit)")
    parser.add_argument("fps", type=float, nargs="?", help="frame rate (not with --until-exit; use --fps)")
    parser.add_argument("--until-exit", action="store_true",
                        help="record a human-driven session until eldenring.exe exits, then extract its frames")
    parser.add_argument("--fps", dest="until_exit_fps", type=float, default=60.0, help="--until-exit frame rate")
    parser.add_argument("--max-seconds", type=float, default=3600.0,
                        help="--until-exit hard recording cap; the game itself is never terminated")
    parser.add_argument("--stop-grace", type=float, default=20.0,
                        help="--until-exit: seconds to let wf-recorder finalize after SIGINT")
    parser.add_argument("--window-timeout", type=float, default=None,
                        help="seconds to wait for a stable window (default 45, or 240 with --until-exit)")
    parser.add_argument("--stable-samples", type=int, default=8)
    parser.add_argument("--stable-interval", type=float, default=0.15)
    parser.add_argument("--allow-unfocused", action="store_true", help="debug only: record even if Hyprland does not report focusHistoryID==0")
    parser.add_argument("--stop-after-player-present", action="store_true", help="keep recording until oracle_player_present, then hold before stopping")
    parser.add_argument("--telemetry", type=Path, help="telemetry JSON path; defaults to <artifact_dir>/er-quickload-telemetry.json")
    parser.add_argument("--min-seconds", type=float, default=0.0, help="minimum recording duration even if the stop condition appears early")
    parser.add_argument("--post-confirm-seconds", type=float, default=8.0, help="extra recording time after player-present is first observed")
    args = parser.parse_args()

    if args.until_exit:
        if args.seconds is not None or args.fps is not None:
            parser.error("--until-exit takes only <out_dir>; use --fps and --max-seconds")
        return record_until_exit(
            args.artifact_dir,
            fps=args.until_exit_fps,
            window_timeout=240.0 if args.window_timeout is None else args.window_timeout,
            max_seconds=args.max_seconds,
            stop_grace=args.stop_grace,
        )
    if args.seconds is None or args.fps is None:
        parser.error("<seconds> and <fps> are required (or pass --until-exit)")
    if args.window_timeout is None:
        args.window_timeout = 45.0

    wf = shutil.which("wf-recorder")
    if not wf:
        raise SystemExit("missing wf-recorder")
    args.artifact_dir.mkdir(parents=True, exist_ok=True)

    w, proof = wait_for_stable_window(
        timeout_s=args.window_timeout,
        samples=max(args.stable_samples, 2),
        interval_s=max(args.stable_interval, 0.05),
        require_focus=not args.allow_unfocused,
    )
    at = list(map(int, w["at"]))
    size = list(map(int, w["size"]))
    geom = f"{at[0]},{at[1]} {size[0]}x{size[1]}"
    out = args.artifact_dir / f"wf-{args.fps:g}fps.mkv"
    telemetry_path = args.telemetry or (args.artifact_dir / "er-quickload-telemetry.json")
    meta = {
        "window": summarize(w),
        "stability_proof": proof,
        "geometry": geom,
        "max_seconds": args.seconds,
        "fps": args.fps,
        "output": str(out),
        "started_recording": True,
        "stop_after_player_present": args.stop_after_player_present,
        "telemetry": str(telemetry_path),
        "min_seconds": args.min_seconds,
        "post_confirm_seconds": args.post_confirm_seconds,
    }
    (args.artifact_dir / "wf-recorder-request.json").write_text(json.dumps(meta, indent=2))
    cmd = [wf, "-g", geom, "-r", str(args.fps), "-D", "-f", str(out)]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    start = time.time()
    stop_reason = "max_seconds"
    player_present_at: float | None = None
    while True:
        elapsed = time.time() - start
        if elapsed >= args.seconds:
            break
        if args.stop_after_player_present and elapsed >= args.min_seconds:
            if player_present_at is None and telemetry_true(telemetry_path, "oracle_player_present"):
                player_present_at = time.time()
                stop_reason = "player_present_hold"
            if player_present_at is not None and time.time() - player_present_at >= args.post_confirm_seconds:
                break
        pause_for(0.2)
    proc.terminate()
    try:
        stdout, stderr = proc.communicate(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        stdout, stderr = proc.communicate()
    result = {
        "cmd": cmd,
        "returncode": proc.returncode,
        "stdout": stdout,
        "stderr": stderr,
        "output_exists": out.exists(),
        "output_size": out.stat().st_size if out.exists() else 0,
        "geometry": geom,
        "window": summarize(w),
        "recorded_seconds": round(time.time() - start, 3),
        "stop_reason": stop_reason,
        "player_present_observed": player_present_at is not None,
    }
    (args.artifact_dir / "wf-recorder-result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps({"done": True, **result}))
    return 0 if out.exists() and out.stat().st_size > 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
