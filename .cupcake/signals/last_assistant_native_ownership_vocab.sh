#!/usr/bin/env bash
# Cupcake signal: last_assistant_native_ownership_vocab
#
# Scans the most recently completed assistant turn of the current session transcript and returns a
# tagged list of risky implementation-vocabulary hits, or empty if the turn is clean. Consumed by
# native_ownership_vocab_reminder.rego, which injects an ADVISORY/non-blocking reminder on the next
# prompt. The reminder is intentionally not a halt: the user asked for caution text sent back to the
# LLM, not a stop/address/pause requirement.
#
# This detects vocabulary that has repeatedly correlated with address-level steering instead of native
# job/queue ownership in this repo: pulse/pump/poke/manual per-frame writes/repeated direct field
# adjustment/broad ad-hoc state windows/address-level steering. It scans assistant prose and tool_use
# inputs from the previous turn so Edit/Write/Bash-introduced comments or code paths are caught too.
# Fail-open (empty output) on errors so a transcript hiccup cannot wedge the session.
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
# The hook event on stdin names this session's transcript; see cupcake_turn_scan.hook_transcript.
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
python3 - <<'PY' 2>/dev/null || true
import json, os, re, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
except Exception:
    sys.exit(0)

transcript = scan.hook_transcript()
if not transcript:
    sys.exit(0)


def assistant_turn_text(ev):
    out = []
    for block in ev.get("message", {}).get("content", []) or []:
        if not isinstance(block, dict):
            continue
        if block.get("type") == "text" and block.get("text"):
            # Strip double-quoted prose spans so quoting the rule itself does not count as using it.
            out.append(re.sub(r'"[^"\\]*(?:\\.[^"\\]*)*"', " ", block["text"]))
        elif block.get("type") == "tool_use":
            # Include tool input JSON so risky vocabulary inserted via Edit/Write/Bash is visible.
            # Do not scrub quotes here: code/comment strings in JSON are exactly what we need to scan.
            try:
                out.append(json.dumps(block.get("input") or {}, sort_keys=True, ensure_ascii=False))
            except Exception:
                pass
    return "\n".join(out)

# The last turn with anything to judge, read from the end of the transcript one turn at a time
# (scan.turn_events_from_end buckets turns the way the whole-file loop this replaced did).
last_turn = ""
for events in scan.turn_events_from_end(transcript):
    bucket = [t for t in (assistant_turn_text(ev) for ev in events if ev.get("type") == "assistant") if t]
    if bucket:
        last_turn = "\n".join(bucket)
        break
if not last_turn:
    sys.exit(0)

scrubbed = last_turn

PATTERNS = [
    ("pulse", re.compile(r"\b(pulse|pulses|pulsed|pulsing)\b", re.IGNORECASE)),
    ("pump", re.compile(r"\b(pump|pumps|pumped|pumping)\b", re.IGNORECASE)),
    ("poke", re.compile(r"\b(poke|pokes|poked|poking)\b", re.IGNORECASE)),
    ("manual-per-frame", re.compile(r"\bmanual\s+(?:per[- ]frame|per\s+frame)\b|\bper[- ]frame\s+(?:manual\s+)?(?:write|writes|adjust|adjustment|steer|steering)\b", re.IGNORECASE)),
    ("direct-field-adjustment", re.compile(r"\b(?:direct|manual|repeated)\s+(?:field|address|memory)\s+(?:write|writes|adjustment|adjustments|steering|patch|patches)\b|\brepeated\s+direct\s+field\s+adjustment\b", re.IGNORECASE)),
    ("ad-hoc-state-window", re.compile(r"\b(?:broad|broaden(?:ed|ing)?|ad[- ]hoc)\s+(?:state\s+)?window(?:s)?\b|\bad[- ]hoc\s+state\b", re.IGNORECASE)),
    ("address-level-steering", re.compile(r"\baddress[- ]level\s+steering\b|\bstate\s+steering\b", re.IGNORECASE)),
]

hits = []
for label, pattern in PATTERNS:
    if pattern.search(scrubbed):
        hits.append(label)

if hits:
    sys.stdout.write("NATIVEVOCAB:" + ",".join(dict.fromkeys(hits)))
PY
