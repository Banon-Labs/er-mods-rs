#!/usr/bin/env python3
"""The `last_assistant_native_ownership_vocab` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_native_ownership_vocab.sh

That file's header says why the signal exists and what it prints. `stop_signal` reads the last turn
with anything to judge, its prose and its tool inputs, from the end of the transcript and prints
`NATIVEVOCAB:<label>[,<label>...]` for each banned vocabulary family it uses, or nothing. Tested
through the signal by scripts/test-native-ownership-vocab-signal.py.
"""
from __future__ import annotations

import json
import re
import sys

PATTERNS = [
    ("pulse", re.compile(r"\b(pulse|pulses|pulsed|pulsing)\b", re.IGNORECASE)),
    ("pump", re.compile(r"\b(pump|pumps|pumped|pumping)\b", re.IGNORECASE)),
    ("poke", re.compile(r"\b(poke|pokes|poked|poking)\b", re.IGNORECASE)),
    ("manual-per-frame", re.compile(r"\bmanual\s+(?:per[- ]frame|per\s+frame)\b|\bper[- ]frame\s+(?:manual\s+)?(?:write|writes|adjust|adjustment|steer|steering)\b", re.IGNORECASE)),
    ("direct-field-adjustment", re.compile(r"\b(?:direct|manual|repeated)\s+(?:field|address|memory)\s+(?:write|writes|adjustment|adjustments|steering|patch|patches)\b|\brepeated\s+direct\s+field\s+adjustment\b", re.IGNORECASE)),
    ("ad-hoc-state-window", re.compile(r"\b(?:broad|broaden(?:ed|ing)?|ad[- ]hoc)\s+(?:state\s+)?window(?:s)?\b|\bad[- ]hoc\s+state\b", re.IGNORECASE)),
    ("address-level-steering", re.compile(r"\baddress[- ]level\s+steering\b|\bstate\s+steering\b", re.IGNORECASE)),
]


def assistant_turn_text(ev):
    out = []
    for block in ev.get("message", {}).get("content", []) or []:
        if not isinstance(block, dict):
            continue
        if block.get("type") == "text" and block.get("text"):
            # Strip double-quoted prose spans so quoting the guard's own words does not count as
            # using them.
            out.append(re.sub(r'"[^"\\]*(?:\\.[^"\\]*)*"', " ", block["text"]))
        elif block.get("type") == "tool_use":
            # Include tool input JSON so risky vocabulary inserted via Edit/Write/Bash is visible.
            # Do not scrub quotes here: code/comment strings in JSON are exactly what we need to scan.
            try:
                out.append(json.dumps(block.get("input") or {}, sort_keys=True, ensure_ascii=False))
            except Exception:  # noqa: BLE001 -- an input that will not serialize is skipped
                pass
    return "\n".join(out)


def stop_signal(hook) -> None:
    # The last turn with anything to judge, read from the end of the transcript one turn at a time
    # (scan.turn_events_from_end buckets turns the way the whole-file loop it replaced did).
    last_turn = ""
    for events in hook.scan.turn_events_from_end(hook.path):
        bucket = [t for t in (assistant_turn_text(ev) for ev in events if ev.get("type") == "assistant") if t]
        if bucket:
            last_turn = "\n".join(bucket)
            break
    if not last_turn:
        return

    hits = []
    for label, pattern in PATTERNS:
        if pattern.search(last_turn):
            hits.append(label)

    if hits:
        sys.stdout.write("NATIVEVOCAB:" + ",".join(dict.fromkeys(hits)))
