#!/usr/bin/env python3
"""Find, sanity-check and focus the Elden Ring Hyprland window by its exact class.

The capture rules every caller relies on live here:

  * Exact class only (`steam_app_1245620`). No title match, no case folding, no fallback to the
    active window. A caller with a wider rule (capture-er-window.py's `--full-res` pid fallback)
    keeps that rule beside its own call.
  * The client list `hyprctl clients -j` returns is filtered in memory and never printed, logged
    or persisted: the other windows belong to the user.
  * `problems` fails closed on an unmapped, hidden or zero-size window. Stricter checks (a
    minimum size, focus) stay with the caller that needs them.

`focus` sends Hyprland's Lua focus dispatcher, addressed by class alone. It fires and forgets;
er-survival-proof.py waits on the compositor's event socket after the same dispatch.

    python3 scripts/er_hypr_window.py --selftest
"""

from __future__ import annotations

import json
import subprocess
import sys
from typing import Any

WINDOW_CLASS = "steam_app_1245620"
HYPRCTL_TIMEOUT_SECONDS = 10


def clients(hyprctl: str = "hyprctl") -> list[dict[str, Any]]:
    """Every client `hyprctl clients -j` reports, dict entries only; [] when the query fails.

    The result holds other people's windows: filter it with `of_class` and never print it.
    """
    try:
        out = subprocess.run([hyprctl, "clients", "-j"], text=True, capture_output=True,
                             timeout=HYPRCTL_TIMEOUT_SECONDS).stdout
        listed = json.loads(out)
    except Exception:
        return []
    if not isinstance(listed, list):
        return []
    return [c for c in listed if isinstance(c, dict)]


def is_class(client: dict[str, Any], window_class: str = WINDOW_CLASS) -> bool:
    return str(client.get("class") or "") == window_class


def of_class(listed: list[dict[str, Any]], window_class: str = WINDOW_CLASS) -> list[dict[str, Any]]:
    """The clients whose class is exactly `window_class`, in hyprctl's order."""
    return [c for c in listed if isinstance(c, dict) and is_class(c, window_class)]


def first_of_class(listed: list[dict[str, Any]], window_class: str = WINDOW_CLASS) -> dict[str, Any] | None:
    for c in of_class(listed, window_class):
        return c
    return None


def problems(w: dict[str, Any]) -> list[str]:
    """Why a window is unsafe to capture by its screen geometry; [] when it is safe."""
    p: list[str] = []
    if w.get("mapped") is False:
        p.append("unmapped")
    if w.get("hidden") is True:
        p.append("hidden")
    at, size = w.get("at") or [], w.get("size") or []
    if len(at) != 2 or len(size) != 2 or int(size[0] or 0) <= 0 or int(size[1] or 0) <= 0:
        p.append("bad_geometry")
    return p


def focus_dispatch(window_class: str = WINDOW_CLASS) -> str:
    """The argument to `hyprctl dispatch` that focuses the window of this class.

    This Hyprland parses the dispatch argument as Lua; `hl.dsp.focus` is top-level and takes a
    table. The classic `focuswindow class:...` form is a Lua syntax error under it.
    """
    return f'hl.dsp.focus({{ window = "class:{window_class}" }})'


def focus(window_class: str = WINDOW_CLASS, hyprctl: str = "hyprctl") -> subprocess.CompletedProcess[str]:
    """Ask Hyprland to focus the window of this class and return hyprctl's answer, unchecked."""
    return subprocess.run([hyprctl, "dispatch", focus_dispatch(window_class)],
                          capture_output=True, text=True, timeout=HYPRCTL_TIMEOUT_SECONDS)


def selftest() -> int:
    import os
    import stat
    import tempfile
    from pathlib import Path

    failures: list[str] = []

    def check(label: str, ok: bool) -> None:
        print(("  ok   " if ok else "  FAIL ") + label)
        if not ok:
            failures.append(label)

    # A recorded `hyprctl clients -j` shape, trimmed to the keys the callers read.
    game = {"address": "0xabc", "class": WINDOW_CLASS, "title": "ELDEN RING", "pid": 4242,
            "at": [0, 0], "size": [2560, 1440], "mapped": True, "hidden": False,
            "focusHistoryID": 0, "fullscreen": 0, "workspace": {"id": 3, "name": "3"}}
    other = {"address": "0xdef", "class": "kitty", "title": "shell", "pid": 7,
             "at": [0, 0], "size": [800, 600], "mapped": True, "hidden": False, "focusHistoryID": 1}
    upper = dict(game, **{"class": WINDOW_CLASS.upper(), "address": "0x1"})
    prefixed = dict(game, **{"class": WINDOW_CLASS + "_x", "address": "0x2"})
    recorded = [other, upper, prefixed, game, "not-a-client"]

    check("only the exact class matches", of_class(recorded) == [game])
    check("case and prefix variants are not the game", first_of_class([upper, prefixed]) is None)
    check("first_of_class keeps hyprctl's order",
          first_of_class([other, game, dict(game, address="0x9")]) is game)
    check("a missing class is not the game", not is_class({"title": "ELDEN RING"}))
    check("a sane window has no problems", problems(game) == [])
    check("unmapped, hidden and zero-size windows fail closed",
          problems(dict(game, mapped=False, hidden=True, size=[0, 0])) == ["unmapped", "hidden", "bad_geometry"])
    check("a window with no geometry fails closed", problems({"mapped": True}) == ["bad_geometry"])
    check("a window without a mapped key is not called unmapped", problems(dict(game, mapped=None)) == [])
    check("the focus dispatch names the class and nothing else",
          focus_dispatch() == 'hl.dsp.focus({ window = "class:steam_app_1245620" })')

    with tempfile.TemporaryDirectory() as raw:
        clients_json = Path(raw) / "clients.json"
        dispatched = Path(raw) / "dispatched.txt"
        hyprctl = Path(raw) / "hyprctl"
        hyprctl.write_text(
            "#!/bin/sh\n"
            f'if [ "$1" = clients ]; then cat "{clients_json}"; exit 0; fi\n'
            f'if [ "$1" = dispatch ]; then printf %s "$2" > "{dispatched}"; echo ok; exit 0; fi\n'
            "exit 1\n",
            encoding="utf-8")
        hyprctl.chmod(hyprctl.stat().st_mode | stat.S_IXUSR)
        clients_json.write_text(json.dumps(recorded), encoding="utf-8")
        check("clients drops non-dict entries", clients(str(hyprctl)) == [other, upper, prefixed, game])
        clients_json.write_text("{not json", encoding="utf-8")
        check("a garbled reply is no clients", clients(str(hyprctl)) == [])
        clients_json.write_text(json.dumps({"class": WINDOW_CLASS}), encoding="utf-8")
        check("a reply that is not a list is no clients", clients(str(hyprctl)) == [])
        check("a missing hyprctl is no clients", clients(os.path.join(raw, "absent")) == [])
        answer = focus(hyprctl=str(hyprctl))
        check("focus sends the Lua dispatch and returns hyprctl's answer",
              dispatched.read_text(encoding="utf-8") == focus_dispatch() and answer.stdout.strip() == "ok")
    print(f"er_hypr_window selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    print(__doc__.strip().splitlines()[0])
    print("usage: python3 scripts/er_hypr_window.py --selftest")
    sys.exit(2)
