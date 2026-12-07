"""Shared logic for the real-oracle tools (imprinter + comparator), user 2026-07-20, and the
telemetry-timeseries readers (`read_jsonl`, `resolve_timeseries`) of gpu-oracle-delta.py and
analyze-core-contention.py.

A telemetry timeseries is a list of per-poll dicts ({"t_ms", ...oracle_* fields...}). The oracle models
a boot/load phase as an ordered sequence of discrete-SEMAPHORE transitions (a tracked field's value
changing). Continuous/noisy fields (fps, frame_ms, play_time_ms, havok_pos, per-frame counters, the
loading-bar frame/permille) are deliberately not step boundaries and are excluded here.
"""
from __future__ import annotations

import json
import os
from pathlib import Path

# Discrete state semaphores whose value change marks a step. Keep imprinter + comparator identical.
DISCRETE_FIELDS = [
    "system_quit_continue_confirm_fresh_deser_count",
    "oracle_system_step_state",
    "oracle_system_step_label",
    "oracle_player_present",
    "oracle_char_name",
    "oracle_player_render_ready",
    "oracle_chr_draw_group_enabled",
    "oracle_chr_render_group_enabled",
    "oracle_chr_enable_render",
    "oracle_now_loading",
    "oracle_fake_loading_any_visible",
    "oracle_loading_bar_enabled",
    "oracle_loading_bar_current_terminal",
    "oracle_loading_screen_close_sent",
    "oracle_load_in_progress_b80",
    "oracle_stepfinish_request_code",
    "oracle_stepfinish_mms_state",
    "oracle_stepfinish_finalize_substate_12a",
    "oracle_stepfinish_warmup",
    "oracle_stepfinish_testnet_stepper_present",
    "oracle_csremo_present",
    "oracle_csremo_remoman_present",
    "oracle_csremo_remo_pending",
    "oracle_play_time_live",
    "oracle_saved_map_c30",
    "sq_repro_state",
]


def read_jsonl(path) -> list[dict]:
    """Every JSON line of a telemetry timeseries, in file order; blank and unparsable lines are
    skipped (a line the DLL was writing when the run was stopped)."""
    rows = []
    for line in Path(path).read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return rows


def resolve_timeseries(path: str, names: tuple[str, ...]) -> str:
    """`path` itself, or when it is a run's artifact directory, the first of `names` in it that
    exists (`path` unchanged when none does). Spelled as given, since the readers print it."""
    if os.path.isdir(path):
        for name in names:
            candidate = os.path.join(path, name)
            if os.path.exists(candidate):
                return candidate
    return path


def load_rows(path: Path) -> list[dict]:
    return sorted(read_jsonl(path), key=lambda r: r.get("t_ms", 0))


def key(v: object) -> str:
    """Canonical comparison key for a transition's to/from value (order-insensitive JSON)."""
    return json.dumps(v, sort_keys=True)


# Epoch / driver markers: kept in the rows (the imprinter slices by deser) but excluded from the
# transition sequence, so a load2 (deser=1) run can be compared against a load1 (deser=0) imprint on
# the game semaphores alone -- the deser value and the sq-repro driver state are phase keys, not steps.
EXCLUDE_FROM_TRANSITIONS = {
    "system_quit_continue_confirm_fresh_deser_count",
    "sq_repro_state",
}


def extract_transitions(rows: list[dict]) -> list[dict]:
    """Ordered list of discrete-semaphore value changes across the timeseries."""
    last: dict[str, object] = {}
    transitions: list[dict] = []
    for r in rows:
        t = r.get("t_ms", 0)
        for f in DISCRETE_FIELDS:
            if f in EXCLUDE_FROM_TRANSITIONS or f not in r:
                continue
            v = r.get(f)
            if f not in last:
                last[f] = v
                transitions.append({"t_ms": t, "field": f, "from": None, "to": v})
                continue
            if v != last[f]:
                transitions.append({"t_ms": t, "field": f, "from": last[f], "to": v})
                last[f] = v
    transitions.sort(key=lambda x: x["t_ms"])
    for i, tr in enumerate(transitions):
        tr["gap_ms"] = tr["t_ms"] - (transitions[i - 1]["t_ms"] if i else 0)
    return transitions


def selftest() -> int:
    import tempfile

    failed = []

    def check(name: str, ok: bool) -> None:
        print(f"  {'ok  ' if ok else 'FAIL'} {name}")
        if not ok:
            failed.append(name)

    with tempfile.TemporaryDirectory() as tmp:
        run = Path(tmp) / "run"
        run.mkdir()
        series = run / "second.jsonl"
        series.write_text('{"t_ms": 20}\n\n  {"t_ms": 10}  \nnot json\n{"t_ms": 30', encoding="utf-8")
        check("read_jsonl keeps file order and skips blank and broken lines",
              read_jsonl(series) == [{"t_ms": 20}, {"t_ms": 10}])
        check("load_rows sorts by t_ms", load_rows(series) == [{"t_ms": 10}, {"t_ms": 20}])
        check("a directory resolves to the first named file in it",
              resolve_timeseries(str(run), ("first.jsonl", "second.jsonl")) == os.path.join(str(run), "second.jsonl"))
        check("a directory with none of them is returned as given",
              resolve_timeseries(str(run), ("first.jsonl",)) == str(run))
        check("a file is returned as typed", resolve_timeseries(str(series), ("x",)) == str(series))
        check("extract_transitions records first values and changes",
              [(t["field"], t["from"], t["to"]) for t in extract_transitions(
                  [{"t_ms": 0, "oracle_now_loading": 1}, {"t_ms": 5, "oracle_now_loading": 0}])]
              == [("oracle_now_loading", None, 1), ("oracle_now_loading", 1, 0)])
    print(f"oracle_common selftest: {'FAIL ' + ', '.join(failed) if failed else 'ok'}")
    return 1 if failed else 0


if __name__ == "__main__":
    import sys

    sys.exit(selftest() if sys.argv[1:] == ["--selftest"] else 2)
