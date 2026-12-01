#!/usr/bin/env python3
"""Replay real past turns through the deferred-offer guard and count how many it would halt.

The `no_deferred_offer` Stop guard is only worth having if it stays quiet on ordinary turns: a guard
that cries wolf gets ignored, which is worse than no guard, and a false positive here blocks a turn
that was allowed to stop -- a genuine external blocker, a question only the user can answer, an
in-game observation with no oracle, a destructive step awaiting approval. Unit tests prove the
shapes the author thought of; this proves the shapes the author did not, by running the real signal
over the session transcripts the agent has actually written.

For every turn boundary in a transcript it builds a fixture from the preceding window of events and
runs `.cupcake/signals/last_assistant_deferred_offer.sh` against it under a temporary home, then
reports every turn that would have been halted and the clause it would have quoted back. Read the
hits: each one is either a real instance of the defect (good) or a false positive to narrow away.

This is how the guard was tuned rather than guessed. The first draft fired on 12 of 1,751 real
turns, and reading them added two narrowings on top of the two the unit tests had already forced:
  * a path or a dotted identifier is not a verb -- `run` lifted out of `/tmp/run.log` made "the full
    log is at /tmp/run.log if you want the long version" read as a parked launch;
  * a verb in a past-tense report defers nothing -- "the shorter answer, if you want it: the offsets
    did not move" needs the sentence to put the verb in the future, behind a next-step phrase or a
    modal of capability, before it counts;
  * an offer whose result is a deletion is destructive even when no verb says so -- "say the word
    and it's gone", about a save-file copy the user had ordered;
  * a judgement the turn says it left to the user is a decision they own, and "a judgement the agent
    deliberately left to you" does not say "your judgement".
The tuned guard fires on 10 of the same 1,751 turns (0.57%): eight are "say the word and I'll ..."
parking real work, and two ask the user to perform an in-game input, which the 2026-07-22 standing
order bans outright -- the agent drives every input itself.

Usage:
    python3 scripts/audit-deferred-offer-false-positives.py [--window=N] [transcript.jsonl ...]

With no arguments it audits the newest transcripts for this repo under ~/.claude/projects/.
Read-only: it never writes to the transcripts, and its fixtures live in a temp dir that is removed.
"""
from __future__ import annotations

import glob
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
SIGNAL = REPO_ROOT / ".cupcake" / "signals" / "last_assistant_deferred_offer.sh"

# The fixture handed to the signal is the last window events before a boundary. Enough for the turn
# and its immediate history; older background launches fall outside it, which can only make the guard
# fire more than in production -- the safe direction for a false-positive audit.
WINDOW = 400

FAKE_PROJECT = "/fake/project/er-quickload"
DEFAULT_TRANSCRIPT_COUNT = 10


def is_real_user_prompt(ev: dict) -> bool:
    if ev.get("type") != "user":
        return False
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content.strip() != ""
    if isinstance(content, list):
        return not any(isinstance(b, dict) and b.get("type") == "tool_result" for b in content)
    return False


def default_transcripts() -> list[str]:
    key = str(REPO_ROOT).replace("/", "-")
    tdir = Path(os.path.expanduser("~/.claude/projects")) / key
    files = sorted(glob.glob(str(tdir / "*.jsonl")), key=os.path.getmtime, reverse=True)
    return files[:DEFAULT_TRANSCRIPT_COUNT]


def would_halt(out: str) -> bool:
    """Apply the policy's rule to a facts line.

    The signal emits facts on every turn whose closing region parks an action, exempt or not, so a
    non-empty line is not a halt. The rule that turns facts into a verdict lives in
    `.cupcake/policies/claude/no_deferred_offer.rego`, and it is restated here rather than guessed
    at: an action was parked, no external blocker was named, nothing only the user can supply was
    needed, and the parked action was not destructive. Counting bare output instead would inflate
    the false-positive number with the very turns the exemptions exist to let through.
    """
    if not out.startswith("DEFEROFFERFACTS|"):
        return False
    fields = {}
    for part in out.split("|"):
        if "=" in part:
            k, _, v = part.partition("=")
            fields[k] = v
    return bool(fields.get("offer")) and all(
        fields.get(k, "0") == "0" for k in ("extblocked", "userneed", "destructive")
    )


def audit(path: str, home: str) -> tuple[int, list[tuple[int, str]]]:
    lines = Path(path).read_text(encoding="utf-8", errors="replace").splitlines()
    boundaries = []
    for i, line in enumerate(lines):
        try:
            ev = json.loads(line)
        except ValueError:
            continue
        if isinstance(ev, dict) and is_real_user_prompt(ev):
            boundaries.append(i)
    boundaries.append(len(lines))  # the turn still open at the end of the transcript

    fixture_dir = Path(home) / ".claude" / "projects" / FAKE_PROJECT.replace("/", "-")
    fixture_dir.mkdir(parents=True, exist_ok=True)
    fixture = fixture_dir / "session.jsonl"

    fires: list[tuple[int, str]] = []
    for boundary in boundaries:
        chunk = lines[max(0, boundary - WINDOW):boundary]
        if not chunk:
            continue
        fixture.write_text("\n".join(chunk) + "\n", encoding="utf-8")
        proc = subprocess.run(
            ["bash", str(SIGNAL)],
            cwd=REPO_ROOT,
            text=True,
            capture_output=True,
            timeout=25,
            env={**os.environ, "HOME": home, "CLAUDE_PROJECT_DIR": FAKE_PROJECT},
        )
        out = proc.stdout.strip()
        if would_halt(out):
            fires.append((boundary, out))
    return len(boundaries), fires


def main() -> int:
    args = sys.argv[1:]
    global WINDOW
    if args and args[0].startswith("--window="):
        WINDOW = int(args[0].split("=", 1)[1])
        args = args[1:]
    paths = args or default_transcripts()
    if not paths:
        print("no transcripts found to audit", file=sys.stderr)
        return 1
    total_turns = 0
    all_fires: list[tuple[str, int, str]] = []
    with tempfile.TemporaryDirectory() as home:
        for path in paths:
            turns, fires = audit(path, home)
            total_turns += turns
            all_fires.extend((Path(path).name[:8], b, o) for b, o in fires)
            print(f"{Path(path).name[:8]}: {turns} turns, {len(fires)} would halt", flush=True)
    print(f"\nTOTAL: {len(all_fires)} halts across {total_turns} real turns")
    for name, boundary, out in all_fires:
        print(f"  {name} line {boundary}: {out[:200]}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
