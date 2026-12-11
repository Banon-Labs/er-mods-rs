#!/usr/bin/env python3
"""Replay real past turns through a Stop guard's signal and count what it would halt.

A Stop guard is only worth having if it stays quiet on ordinary turns: one that cries wolf gets
ignored, which is worse than no guard, and a false positive blocks a turn that was entitled to stop.
Unit tests prove the shapes the author thought of; a replay proves the shapes the author did not, by
running the shipped signal over the session transcripts this repo has actually produced and applying
the policy's own conjunction to its facts line. Read the hits: each is either a real instance of the
defect (good) or a false positive to narrow away. Counting bare signal output instead would inflate
the number with the very turns the exemptions exist to let through, so each guard's verdict below
restates the rule in its `.rego` rather than guessing at it.

Usage:

    python3 scripts/cupcake_replay.py --list
    python3 scripts/cupcake_replay.py <guard> [--limit N | --all] [--window N] [--fast] [--arm A]
                                      [--out F.json] [transcript.jsonl ...]
    python3 scripts/cupcake_replay.py --diff OLD.json NEW.json
    python3 scripts/cupcake_replay.py paragraphs [--limit N] [--examples N] [transcript.jsonl ...]
    python3 scripts/cupcake_replay.py raw --signals A,B [--root DIR] [--per N] [--out F.json]
                                      [transcript.jsonl ...]
    python3 scripts/cupcake_replay.py --selftest

`raw` keeps every named signal's stdout byte for byte at every boundary instead of a verdict, so a
refactor of shared helpers can show it moved nothing: replay the old tree with `--root` (a `git
archive` of the base commit) and the checkout without it, then `--diff` the two files. It runs the
signals in this process over the same windows as window mode.

With no transcripts it reads the guard's default number of newest `*.jsonl` in the main checkout's
Claude Code project directory (`cupcake_turn_scan.default_transcript_dir`, so a worktree replays the
main checkout's sessions). Read-only on the transcripts; fixtures live in a temporary directory.

Two ways a boundary is replayed, per guard:

  window  The fixture is the last `--window` events (default 400) before the boundary, written under
          a temporary `HOME` as the session transcript, and the signal runs as a `bash` subprocess the
          way the hook runs it. Older events fall outside the window, which can only make a guard
          fire more than in production -- the safe direction for a false-positive count. `--fast`
          runs the same window in this process instead: the signal's `cupcake_stop_signal.py` call
          is made here (every last_assistant_* signal hands its work to that runner; a wrapper's
          bash prelude and `timeout` cap are not run), or, for an older checkout given to `raw
          --root`, its python body is lifted out of its `python3 - <<'PY'` heredoc, and either is
          executed with `cupcake_turn_scan`'s loader
          stubbed to hand back the window -- same code, same facts line, 2,000 boundaries in seconds
          rather than ten minutes. It was compared with the subprocess path on a whole transcript for
          described-next-step; the subprocess path stays the default because it proves the wrapper
          and the environment as well.
  whole   The signal sees the whole transcript up to the boundary, as in production, always in this
          process. For a guard whose receiver scan reads every earlier Monitor and background launch
          (ask-without-receiver), a window would invent halts. idle-hold also stands in what ran:
          what is running is measured from the process table at Stop, which a replay cannot have,
          so `--live transcript` (default) builds the session report from the transcript prefix --
          every Bash task the main transcript shows still running and every agent it shows working.
          That over-reports (a task whose notification never arrived reads as running forever) and
          misses a subagent's own shells, which the main transcript never shows. `--live off` stands
          in "nothing measurable", which must reproduce the signal as it was before the naming check.

Boundaries: by default every real user prompt (the Stop hook fired on the turn before it) plus the
end of the transcript. admission-with-defence and narrated-action count a boundary only when the turn
before it actually ended: an interrupted turn (`[Request interrupted by user]`, where the Stop hook
never fires) and harness bookkeeping that arrives as a "user" event (a task notification, a slash
command and its stdout, a system reminder) are both excluded. Adjacent boundaries can report one turn
twice, so a halt count is boundaries, not distinct turns, and errs high.

`--out` writes {guard, boundaries, seconds, errors, hits} as JSON; `--diff` compares two such files
-- the way to judge a rule change by exactly which real verdicts it moves. `--signal <older copy>`
replays another copy of the guard's signal for the "before" side, e.g.
`cupcake_replay.py idle-hold --signal old.sh --live off --out before.json`. A boundary present in only
one replay (a transcript that grew in between) is shown as appearing or vanishing.

`paragraphs` is not a signal replay: it scores every turn three ways for the wall-of-text guard, so
the cost of a counting scheme is a measured number rather than an argument:

    whole-turn   every text block in the turn summed together (what the guard did until 2026-08-22)
    max-run      the longest contiguous run of prose -- text blocks with no tool call between them
    closing      the paragraphs of the closing run, if the turn ended on prose

`whole-turn` counts a tool-heavy turn's one-line preambles as paragraphs: eleven "Now let me check X."
lines interleaved with eleven tool calls scored the same as an eleven-paragraph essay.

How each guard was tuned with this (the counts each policy file cites) is in that policy's comments.
"""
from __future__ import annotations

import argparse
import dataclasses
import io
import importlib
import json
import os
import re
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

REPO_ROOT = Path(__file__).resolve().parents[1]
SIGNALS = REPO_ROOT / ".cupcake" / "signals"
if str(REPO_ROOT / "scripts") not in sys.path:
    sys.path.insert(0, str(REPO_ROOT / "scripts"))

import cupcake_turn_scan as scan  # noqa: E402  (path set above)
import starved_or_hung  # noqa: E402  (path set above)

WINDOW = 400
FAKE_PROJECT = "/fake/project/er-quickload"
NON_PROMPT_MARKERS = (
    "<task-notification>",
    "[Request interrupted by user]",
    "<system-reminder>",
    "<command-name>",
    "<command-message>",
    "<local-command-stdout>",
    "A session-scoped Stop hook is now active",
)
INTERRUPT_MARKER = "[Request interrupted by user]"


# --- verdicts: each restates its policy's conjunction -----------------------------------------
#
# A verdict takes the signal's stdout and returns hits as (arm, kind, detail); kind is "halt" or
# "exempt-<why>" for an arm that reports its exemptions. No hits means the turn passes.

Hit = tuple[str, str, str]


def facts(out: str, tag: str) -> dict[str, str]:
    """The `key=value` fields of a `TAG|k=v|...` facts line, or {} when the line is not one."""
    if not out.startswith(tag):
        return {}
    parsed: dict[str, str] = {}
    for part in out.split("|"):
        if "=" in part:
            key, _, value = part.partition("=")
            parsed[key] = value
    return parsed


def clear(parsed: dict[str, str], *keys: str) -> bool:
    return all(parsed.get(k, "0") == "0" for k in keys)


def admission_verdict(out: str) -> list[Hit]:
    """no_admission_with_defence.rego: an admission diluted, not solicited, not blocked."""
    p = facts(out, "ADMISSIONFACTS|")
    if p.get("admission") and p.get("dilution") and clear(p, "solicited", "blocked"):
        return [(p.get("kind", "dilution"), "halt", out)]
    return []


def challenged_verdict(out: str) -> list[Hit]:
    """no_explanation_instead_of_correction.rego: `defence` (a challenged choice justified instead
    of changed) and `pivot` (a short concession, then a long defence), in a turn that changed
    nothing, was not blocked and asked nothing."""
    p = facts(out, "CHALLENGEFACTS|")
    if not p or not clear(p, "changed", "blocked", "asked"):
        return []
    if p.get("defence") and p.get("challenge"):
        return [("defence", "halt", out)]
    if p.get("pivot"):
        return [("pivot", "halt", out)]
    return []


def deferred_evidence_verdict(out: str) -> list[Hit]:
    """no_deferred_evidence_read.rego: evidence named, nothing opened it, it exists, the user is
    not needed, no blocker stated, nothing carrying the read."""
    p = facts(out, "DEFERFACTS|")
    if p.get("deferral") and clear(p, "consulted", "future", "userneed", "blocked", "carried"):
        return [("deferral", "halt", out)]
    return []


def deferred_offer_verdict(out: str) -> list[Hit]:
    """no_deferred_offer.rego: an action parked, no external blocker, nothing only the user can
    supply, and the parked action not destructive."""
    p = facts(out, "DEFEROFFERFACTS|")
    if p.get("offer") and clear(p, "extblocked", "userneed", "destructive"):
        return [("offer", "halt", out)]
    return []


def described_next_step_verdict(out: str) -> list[Hit]:
    """no_described_next_step.rego: a next step named, nothing began it, the user not asked, no
    blocker, nothing carrying it."""
    p = facts(out, "NEXTSTEPFACTS|")
    if p.get("nextstep") and clear(p, "acted", "blocked", "handoff", "carried"):
        return [("nextstep", "halt", out)]
    return []


def future_commitment_verdict(out: str) -> list[Hit]:
    """no_future_tense_commitment.rego: a future-tense commitment, or delegation reported as done."""
    p = facts(out, "FUTUREFACTS|")
    if p.get("commit") and clear(p, "acted", "blocked", "planasked", "deferred", "conditional"):
        return [("commit", "halt", out)]
    if p.get("delegation") and clear(p, "reported", "instructed"):
        return [("delegation", "halt", out)]
    return []


def narrated_verdict(out: str) -> list[Hit]:
    """no_narrated_action.rego: narration of an action, not reported, no launch banner, not blocked."""
    p = facts(out, "NARRATIONFACTS|")
    if p.get("narration") and clear(p, "reported", "banner", "blocked"):
        return [(p.get("actionclass", "work"), "halt", out)]
    return []


def any_output_verdict(arm: str) -> Callable[[str], list[Hit]]:
    """For a signal that prints only when it halts."""
    return lambda out: [(arm, "halt", out)] if out else []


def tagged_verdict(arm: str, tag: str) -> Callable[[str], list[Hit]]:
    return lambda out: [(arm, "halt", out[len(tag):])] if out.startswith(tag) else []


def idle_hold_kind(out: str) -> str:
    head = out.split("\n", 1)[0].split(":", 1)[0]
    return head + ("+UNNAMED" if "\nUNNAMED:" in out else "")


def idle_hold_verdict(out: str) -> list[Hit]:
    """last_assistant_idle_hold.sh prints a tag for each paused closer; every tag is reported."""
    return [(idle_hold_kind(out), "halt", out)] if out else []


# The diagnosis signal feeds several rules; each arm reports its exemptions as well as its halts.

def _diag_arm(clause_key: str, exemptions: tuple[tuple[str, str], ...], extra=None):
    def arm(p: dict[str, str]) -> tuple[str, str] | None:
        clause = p.get(clause_key, "")
        if not clause:
            return None
        if extra:
            early = extra(p)
            if early:
                return (early, clause)
        for key, label in exemptions:
            if p.get(key, "0") != "0":
                return (label, clause)
        return ("halt", clause)
    return arm


def _handback(p: dict[str, str]) -> tuple[str, str] | None:
    clause = p.get("handback", "")
    if not clause:
        return None
    for key, label in (("extblocked", "exempt-extblocked"), ("userneed", "exempt-userneed"),
                       ("carried", "exempt-carried")):
        if p.get(key, "0") != "0":
            return (label, clause)
    if p.get("handbackkind", "b") == "a" and p.get("didwork", "0") != "0":
        return ("exempt-delivered", clause)
    return ("halt", clause)


DIAG_ARMS = {
    # `ER-EFFECTS-NO-PROMISSORY-CLOSER`: work announced in the closing prose, nothing written.
    "promissory": _diag_arm("promise", (("edited", "exempt-edited"), ("blocked", "exempt-blocked"))),
    # Its second shape: the evidence answering the turn's question named, the read left for later.
    "unread": _diag_arm("unread", (("consulted", "exempt-consulted"), ("future", "exempt-future"),
                                   ("userneed", "exempt-userneed"), ("blocked", "exempt-blocked"))),
    # `ER-EFFECTS-NO-ZERO-INFORMATION-STOP`. Reads `extblocked`, not the broader `blocked`: naming the
    # user as the dependency must not buy silence for work the agent owns. Kind a ("you need do
    # nothing") convicts a turn that did no work and exonerates one that did.
    "handback": _handback,
    # `ER-EFFECTS-NO-DEFERRED-INVESTIGATION`: the agent's own next move named instead of taken.
    # `asked` is not read: five of the six closers this arm was built from answered, then stopped.
    "deferral": _diag_arm("deferral", (("edited", "exempt-edited"), ("blocked", "exempt-blocked"),
                                       ("userneed", "exempt-userneed"), ("future", "exempt-future"))),
    # Admitted unfixed (2026-10-18): yields to the diagnosis arm unless the user asked; `nofix` (the
    # prompt forbade changes) exempts.
    "unfixed": _diag_arm("unfixed", (("edited", "exempt-edited"), ("committed", "exempt-committed"),
                                     ("blocked", "exempt-blocked"), ("nofix", "exempt-nofix")),
                         extra=lambda p: "yield-diagnosis" if p.get("diagnosis", "") and p.get("asked", "0") == "0" else None),
    # A claim admitted unchecked where the check needs no run (2026-10-18); not gated on `edited`.
    "unchecked": _diag_arm("unchecked", (("blocked", "exempt-blocked"), ("userneed", "exempt-userneed"),
                                         ("future", "exempt-future"))),
}


def diagnosis_verdict(out: str) -> list[Hit]:
    p = facts(out, "DIAGFACTS|")
    hits = []
    for name, arm in DIAG_ARMS.items():
        got = arm(p)
        if got:
            hits.append((name, got[0], got[1]))
    return hits


# --- the guard table --------------------------------------------------------------------------


@dataclass
class Guard:
    signal: str
    verdict: Callable[[str], list[Hit]]
    mode: str = "window"            # window | whole
    boundaries: str = "prompts"     # prompts | ended
    limit: int | None = 10          # newest transcripts read by default; None is every one
    sibling: str | None = None      # a signal whose own arm takes a halt first (deferred-evidence)
    live: bool = False              # idle-hold: stand in the session report
    note: str = ""


GUARDS: dict[str, Guard] = {
    "admission-with-defence": Guard("last_assistant_admission_with_defence.sh", admission_verdict,
                                    boundaries="ended"),
    "challenged-convention": Guard("last_assistant_challenged_convention.sh", challenged_verdict),
    "deferred-evidence-read": Guard(
        "last_assistant_deferred_evidence_read.sh", deferred_evidence_verdict,
        sibling="last_assistant_diagnosis_without_fix.sh",
        note="a halt the diagnosis signal's `unread` arm also takes is shown as yielded; --raw-only skips that"),
    "deferred-offer": Guard("last_assistant_deferred_offer.sh", deferred_offer_verdict),
    "described-next-step": Guard("last_assistant_described_next_step.sh", described_next_step_verdict),
    "diagnosis": Guard("last_assistant_diagnosis_without_fix.sh", diagnosis_verdict,
                       note="arms: " + ", ".join(DIAG_ARMS) + "; exempt matches are listed too"),
    "future-commitment": Guard("last_assistant_future_commitment.sh", future_commitment_verdict),
    "narrated-action": Guard("last_assistant_narrated_action.sh", narrated_verdict, boundaries="ended"),
    "unexecuted-promise": Guard("last_assistant_unexecuted_promise.sh", any_output_verdict("promise"), limit=3),
    "ask-without-receiver": Guard("last_assistant_ask_without_receiver.sh",
                                  tagged_verdict("ask", "ASKNORECEIVER:"), mode="whole", limit=None),
    "idle-hold": Guard("last_assistant_idle_hold.sh", idle_hold_verdict, mode="whole", limit=40, live=True),
}


# --- boundaries -------------------------------------------------------------------------------


def event_text(ev: dict) -> str:
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(b.get("text") or "" for b in content if isinstance(b, dict) and b.get("type") == "text")
    return ""


def is_turn_ending_prompt(ev: dict) -> bool:
    """A real user prompt that is not harness bookkeeping arriving as a user event."""
    if not scan.is_real_user_prompt(ev):
        return False
    text = event_text(ev).strip()
    return bool(text) and not any(text.startswith(marker) for marker in NON_PROMPT_MARKERS)


def boundaries(lines: list[str], rule: str) -> list[int]:
    """Line indices where the Stop hook fired on the turn before, plus the end when it counts."""
    out = []
    last_text = last_interrupt = -1
    for i, line in enumerate(lines):
        try:
            ev = json.loads(line)
        except ValueError:
            continue
        if not isinstance(ev, dict):
            continue
        if rule == "prompts":
            if scan.is_real_user_prompt(ev):
                out.append(i)
            continue
        if ev.get("type") == "assistant" and event_text(ev).strip():
            last_text = i
        if ev.get("type") == "user" and INTERRUPT_MARKER in event_text(ev):
            last_interrupt = i
        if is_turn_ending_prompt(ev) and last_interrupt < last_text:
            out.append(i)
    if rule == "prompts" or last_interrupt < last_text:
        out.append(len(lines))  # the turn still open at the end of the transcript
    return out


# --- running a signal -------------------------------------------------------------------------


# A signal that hands its work to `scripts/cupcake_stop_signal.py <module> [<function>]`, with an
# optional `timeout <seconds>` cap in front (last_assistant_merged_worktree.sh caps its run at 13 s).
# The replay runs the call in this process, so the cap is not applied here.
RUNNER_RE = re.compile(
    r'^(?:timeout \d+ )?python3 "\$root/scripts/cupcake_stop_signal\.py" ([A-Za-z_]\w*)(?: ([A-Za-z_]\w*))?'
    r' 2>/dev/null \|\| true$',
    re.MULTILINE)
HEREDOC_RE = re.compile(r"^(?:timeout \d+ )?python3 - <<'PY'.*$", re.MULTILINE)


def signal_body(path: Path) -> object:
    """The signal's python program, compiled: the body between `python3 - <<'PY'` and the closing
    `PY`, or a call of `cupcake_stop_signal.run(<module>, <function>)` for a signal that execs the
    shared runner.

    Lifting it rather than copying it is the point: a copy is a second rule that drifts, and a
    replay exists to measure the rule that ships. Only a heredoc that opens a line counts, so a
    pattern quoting `python3 - <<'PY'` inside the program is not taken for a second one.
    """
    text = path.read_text(encoding="utf-8")
    heredocs = list(HEREDOC_RE.finditer(text))
    if not heredocs:
        runner = RUNNER_RE.search(text)
        if runner is None:
            raise SystemExit(f"{path.name} holds no python heredoc and runs no cupcake_stop_signal module")
        call = f"import cupcake_stop_signal as _runner\n_runner.run({runner.group(1)!r}, {runner.group(2)!r})\n"
        return compile(call, str(path), "exec")
    if len(heredocs) != 1:
        raise SystemExit(f"{path.name} holds other than one python heredoc; replay it without --fast")
    start = heredocs[0].end() + 1
    return compile(text[start:text.rindex("\nPY")], str(path), "exec")


def run_in_process(code: object, path: str, events: list[dict], prepare=None) -> str:
    """Execute a lifted signal body with the transcript loader handing back `events`."""
    scan.hook_transcript = lambda *a, **k: path
    scan.load_events = lambda *a, **k: events
    if prepare:
        prepare(path, events)
    captured = io.StringIO()
    real_stdout = sys.stdout
    sys.stdout = captured
    try:
        exec(code, {"__name__": "__main__"})
    except SystemExit:
        pass  # the signal exits early on every turn it has nothing to say about
    finally:
        sys.stdout = real_stdout
    return captured.getvalue().strip()


class WindowRunner:
    """Each boundary's last `window` lines as the fixture transcript, under a temporary `HOME`."""

    def __init__(self, home: str, window: int):
        self.home = home
        self.window = window
        fixture_dir = Path(home) / ".claude" / "projects" / FAKE_PROJECT.replace("/", "-")
        fixture_dir.mkdir(parents=True, exist_ok=True)
        self.fixture = fixture_dir / "session.jsonl"

    def write(self, lines: list[str], boundary: int) -> bool:
        chunk = lines[max(0, boundary - self.window):boundary]
        if not chunk:
            return False
        self.fixture.write_text("\n".join(chunk) + "\n", encoding="utf-8")
        self.chunk = chunk
        return True

    def run(self, signal: str) -> str:
        # Windows of scripts/starved_or_hung.py: a signal starved of CPU gets more; a hung or
        # spinning one raises.
        proc = starved_or_hung.run(
            ["bash", str(SIGNALS / signal)],
            input=json.dumps({"transcript_path": str(self.fixture)}),
            cwd=REPO_ROOT,
            text=True,
            env={**os.environ, "HOME": self.home, "CLAUDE_PROJECT_DIR": FAKE_PROJECT},
        )
        return proc.stdout.strip()


class FastWindowRunner(WindowRunner):
    def __init__(self, home: str, window: int, signals: list[str]):
        super().__init__(home, window)
        os.environ.setdefault("CUPCAKE_SIGNAL_REPO_ROOT", str(REPO_ROOT))
        self.codes = {name: signal_body(SIGNALS / name) for name in signals}

    def run(self, signal: str) -> str:
        events = []
        for line in self.chunk:
            try:
                ev = json.loads(line)
            except ValueError:
                continue
            if isinstance(ev, dict):
                events.append(ev)
        return run_in_process(self.codes[signal], str(self.fixture), events)


def live_stand_in(mode: str):
    """idle-hold's session report, built from the transcript prefix (see the module docstring)."""
    import cupcake_session_tasks as tasks

    def prepare(path: str, events: list[dict]) -> None:
        def report(*_a, **_k):
            shells = [tasks.Shell(t.task_id, 0, 0.0, 0.0, [], "main", "", t.command)
                      for t in scan.running_background_tasks(events) if t.kind == "bash"]
            agents = [(a, "main") for a in scan.subagent_states(events) if a.state in ("running", "waiting")]
            return {"session": "replay", "claude_pid": 0, "shells": shells, "agents": agents, "descriptions": {}}

        tasks.hook_report = report if mode == "transcript" else (lambda *a, **k: None)
        os.environ["CUPCAKE_SIGNAL_EVENT"] = json.dumps({"hook_event_name": "Stop", "transcript_path": path})

    return prepare


# --- one replay ------------------------------------------------------------------------------


def replay_window(guard: Guard, paths: list[str], window: int, fast: bool, raw_only: bool) -> dict:
    hits: dict[str, dict] = {}
    total = 0
    signals = [guard.signal] + ([guard.sibling] if guard.sibling and not raw_only else [])
    with tempfile.TemporaryDirectory() as home:
        runner = FastWindowRunner(home, window, signals) if fast else WindowRunner(home, window)
        for path in paths:
            lines = Path(path).read_text(encoding="utf-8", errors="replace").splitlines()
            cuts = boundaries(lines, guard.boundaries)
            total += len(cuts)
            found = 0
            for boundary in cuts:
                if not runner.write(lines, boundary):
                    continue
                verdicts = guard.verdict(runner.run(guard.signal))
                if not verdicts:
                    continue
                if guard.sibling and not raw_only and any(k == "halt" for _, k, _ in verdicts):
                    if facts(runner.run(guard.sibling), "DIAGFACTS|").get("unread"):
                        verdicts = [(a, "yielded" if k == "halt" else k, d) for a, k, d in verdicts]
                for arm, kind, detail in verdicts:
                    hits[f"{Path(path).name[:8]}:{boundary}:{arm}"] = {"arm": arm, "kind": kind, "out": detail}
                found += sum(1 for _, k, _ in verdicts if k == "halt")
            print(f"{Path(path).name[:8]}: {len(cuts)} boundaries, {found} would halt", flush=True)
    return {"boundaries": total, "hits": hits, "errors": []}


def replay_whole(guard: Guard, paths: list[str], live: str) -> dict:
    os.environ["CUPCAKE_SIGNAL_REPO_ROOT"] = str(REPO_ROOT)
    load_events, is_prompt = scan.load_events, scan.is_real_user_prompt
    code = signal_body(SIGNALS / guard.signal)
    prepare = live_stand_in(live) if guard.live else None
    total, hits, errors = 0, {}, []
    try:
        for path in paths:
            events = load_events(path)
            cuts = [i for i, ev in enumerate(events) if i > 0 and is_prompt(ev)] + [len(events)]
            for cut in cuts:
                if cut == 0:
                    continue
                total += 1
                try:
                    out = run_in_process(code, path, events[:cut], prepare)
                except Exception as exc:  # a crash in the signal is fail-open in production
                    errors.append(f"{Path(path).name}:{cut}: {exc!r}")
                    continue
                verdicts = guard.verdict(out)
                if not verdicts:
                    continue
                turn = scan.last_text_turn(scan.split_turns(events[:cut]))
                runs = turn.text_runs if turn else []
                closing = (runs[-1] if runs else "")[:300]
                for arm, kind, detail in verdicts:
                    hits[f"{Path(path).name}:{cut}"] = {"arm": arm, "kind": kind, "out": detail, "closing": closing}
    finally:
        scan.load_events = load_events
    return {"boundaries": total, "hits": hits, "errors": errors}


def summarize(name: str, result: dict, arm_filter: str | None) -> None:
    hits = {k: v for k, v in result["hits"].items() if not arm_filter or v["arm"] == arm_filter}
    total = max(result["boundaries"], 1)
    halts = [v for v in hits.values() if v["kind"] == "halt"]
    by_arm: dict[str, list[int]] = {}
    for v in hits.values():
        counts = by_arm.setdefault(v["arm"], [0, 0])
        counts[0 if v["kind"] == "halt" else 1] += 1
    breakdown = ", ".join(f"{a}: {h} halt{'s' if h != 1 else ''}" + (f" + {o} exempt/yielded" if o else "")
                          for a, (h, o) in sorted(by_arm.items()))
    print(f"\n{name}: {len(halts)} halts across {result['boundaries']} boundaries "
          f"({100.0 * len(halts) / total:.2f}%), {len(result['errors'])} errors, {result.get('seconds', 0)} s"
          + (f" -- {breakdown}" if breakdown else ""))
    for key, v in hits.items():
        print(f"  {key} [{v['arm']} {v['kind']}]: {' '.join(v['out'].split())[:300]}")
    for error in result["errors"][:20]:
        print(f"  error {error}")


def diff(old_path: str, new_path: str) -> int:
    old = json.loads(Path(old_path).read_text(encoding="utf-8"))
    new = json.loads(Path(new_path).read_text(encoding="utf-8"))
    oh, nh = old["hits"], new["hits"]
    print(f"boundaries: {old['boundaries']} -> {new['boundaries']}; hits: {len(oh)} -> {len(nh)}")
    for key in sorted(set(oh) | set(nh)):
        a, b = oh.get(key), nh.get(key)
        if a == b:
            continue
        if b is None:
            print(f"  no longer hits  {key} [{a['arm']} {a['kind']}]: {a['out'][:200]}")
        elif a is None:
            print(f"  now hits        {key} [{b['arm']} {b['kind']}]: {b['out'][:200]}")
        else:
            print(f"  changed         {key}: [{a['arm']} {a['kind']}] {a['out'][:120]!r} -> "
                  f"[{b['arm']} {b['kind']}] {b['out'][:120]!r}")
        closing = (b or a).get("closing")
        if closing:
            print(f"      closing: {closing[:200]!r}")
    return 0


# --- raw: every signal's stdout, for a refactor that must not move one byte ----------------------


def use_root(root: Path) -> Path:
    """Run the signals and helpers of another checkout (an exported baseline) in this process."""
    global scan
    root = root.resolve()
    for name in [m for m in sys.modules if m.startswith("cupcake_") and m != "cupcake_replay"]:
        del sys.modules[name]
    sys.path.insert(0, str(root / "scripts"))
    os.environ["CUPCAKE_SIGNAL_REPO_ROOT"] = str(root)
    scan = importlib.import_module("cupcake_turn_scan")
    return root / ".cupcake" / "signals"


def run_raw(code: object) -> str:
    """A lifted signal body's exact stdout; a raise is recorded, since a crash is a verdict too."""
    captured = io.StringIO()
    real_stdout = sys.stdout
    sys.stdout = captured
    try:
        exec(code, {"__name__": "__main__"})
    except SystemExit:
        pass
    except Exception as exc:  # noqa: BLE001 -- production fails open here; the replay records it
        captured.write(f"\n<raised {type(exc).__name__}>")
    finally:
        sys.stdout = real_stdout
    return captured.getvalue()


def replay_raw(signals: list[str], signal_dir: Path, paths: list[str], window: int, per: int) -> dict:
    """Each boundary's window, run through every named signal in this process, output kept verbatim.

    No loader is stubbed: the window is written as the session transcript and the hook event names
    it, so a signal that reads the file itself (from the end, or line by line) reads it too. What
    runs is measured from the process table at Stop, which a replay cannot have, so
    `cupcake_session_tasks.hook_report` stands in nothing, as `--live off` does for idle-hold.
    """
    try:
        tasks = importlib.import_module("cupcake_session_tasks")
        tasks.hook_report = lambda *_a, **_k: None
    except Exception:  # noqa: BLE001 -- a checkout without it has no signal reading it
        pass
    codes = {name: signal_body(signal_dir / name) for name in signals if (signal_dir / name).is_file()}
    for name in sorted(set(signals) - set(codes)):
        print(f"{name}: no such signal in {signal_dir}, skipped", flush=True)
    hits: dict[str, dict] = {}
    total = 0
    with tempfile.TemporaryDirectory() as home:
        runner = WindowRunner(home, window)
        for path in paths:
            lines = Path(path).read_text(encoding="utf-8", errors="replace").splitlines()
            cuts = boundaries(lines, "prompts")
            cuts = cuts[-per:] if per else cuts
            for boundary in cuts:
                if not runner.write(lines, boundary):
                    continue
                total += 1
                os.environ["CUPCAKE_SIGNAL_EVENT"] = json.dumps(
                    {"hook_event_name": "Stop", "transcript_path": str(runner.fixture)})
                for name, code in codes.items():
                    out = run_raw(code)
                    if out:
                        hits[f"{name}|{Path(path).name[:8]}:{boundary}"] = {"arm": name, "kind": "out", "out": out}
            print(f"{Path(path).name[:8]}: {len(cuts)} boundaries", flush=True)
    return {"boundaries": total, "hits": hits, "errors": []}


def default_transcripts(limit: int | None) -> list[str]:
    import glob

    files = sorted(glob.glob(os.path.join(scan.default_transcript_dir(), "*.jsonl")), key=os.path.getmtime, reverse=True)
    return files if limit is None else files[:limit]


# --- paragraphs (the wall-of-text counting schemes) ---------------------------------------------


def paragraph_scores(turn) -> tuple[int, int, int]:
    """(whole-turn, max-run, closing) paragraph counts for one turn."""
    runs = turn.text_runs
    if not runs:
        return 0, 0, 0
    whole = len(scan.prose_paragraphs("\n\n".join(runs)))
    max_run = max(len(scan.prose_paragraphs(r)) for r in runs)
    idx = turn.last_text_index
    closing = 0 if idx < 0 or turn.tool_after(idx) else len(scan.prose_paragraphs(turn.blocks[idx][1]))
    return whole, max_run, closing


def paragraphs(paths: list[str], examples: int) -> int:
    totals = {"turns": 0, "whole": 0, "run": 0, "closing": 0}
    only_narration: list[tuple[str, int, int]] = []
    still_fires: list[tuple[str, int, str]] = []
    for path in paths:
        for turn in scan.split_turns(scan.load_events(path)):
            if not turn.texts:
                continue
            whole, max_run, closing = paragraph_scores(turn)
            totals["turns"] += 1
            totals["whole"] += whole > 1
            totals["run"] += max_run > 1
            totals["closing"] += closing > 1
            if whole > 1 and max_run <= 1 and len(only_narration) < 200:
                only_narration.append((os.path.basename(path), whole, len(turn.text_runs)))
            if max_run > 1 and len(still_fires) < 200:
                still_fires.append((os.path.basename(path), max_run, " ".join(turn.text_runs[0].split())[:70]))
    turns = max(totals["turns"], 1)
    print(f"transcripts={len(paths)}  turns with prose={totals['turns']}")
    for label, key in (("whole-turn", "whole"), ("max-run   ", "run"), ("closing   ", "closing")):
        print(f"  {label} > 1 paragraph : {totals[key]:5d}  ({100 * totals[key] / turns:.0f}%)")
    print(f"\nturns the OLD whole-turn count flagged that are only interleaved narration: {len(only_narration)}")
    for row in only_narration[:examples]:
        print(f"   {row[0]}  whole={row[1]} across {row[2]} separate prose runs")
    print(f"\nturns max-run still flags (real multi-paragraph messages): {len(still_fires)}")
    for row in still_fires[:examples]:
        print(f"   {row[0]}  paragraphs={row[1]}  {row[2]!r}")
    return 0


# --- selftest -------------------------------------------------------------------------------------


def selftest() -> int:
    failures: list[str] = []

    def case(label: str, ok: bool, detail: object = "") -> None:
        if not ok:
            failures.append(f"{label}: {detail}")

    for name, guard in GUARDS.items():
        case(f"{name}: signal exists", (SIGNALS / guard.signal).is_file(), guard.signal)
        case(f"{name}: signal body lifts", signal_body(SIGNALS / guard.signal) is not None)

    # A runner call lifts to that call; a heredoc quoted inside a program is not a second heredoc.
    with tempfile.TemporaryDirectory() as tmp:
        runner_sh = Path(tmp, "r.sh")
        runner_sh.write_text('# runs cupcake_stop_signal.py with no module here\n'
                             'python3 "$root/scripts/cupcake_stop_signal.py" cupcake_x stop_signal 2>/dev/null || true\n')
        names = signal_body(runner_sh).co_names
        case("a runner call lifts to cupcake_stop_signal.run", ("cupcake_stop_signal" in names, "run" in names),
             (True, True))
        program_sh = Path(tmp, "p.sh")
        program_sh.write_text('python3 "$root/scripts/cupcake_stop_signal.py" cupcake_y 2>/dev/null || true\n')
        case("a program call lifts too", "run" in signal_body(program_sh).co_names, True)
        capped_sh = Path(tmp, "c.sh")
        capped_sh.write_text('timeout 13 python3 "$root/scripts/cupcake_stop_signal.py" cupcake_z stop_signal'
                             ' 2>/dev/null || true\n')
        case("a runner call under a timeout cap lifts too", "cupcake_z" in signal_body(capped_sh).co_consts, True)
        capped_heredoc = Path(tmp, "ch.sh")
        capped_heredoc.write_text("timeout 13 python3 - <<'PY' 2>/dev/null || true\nprint('capped')\nPY\n")
        case("a heredoc under a timeout cap lifts too", "capped" in signal_body(capped_heredoc).co_consts, True)
        prelude_sh = Path(tmp, "pre.sh")
        prelude_sh.write_text('verdict="UNKNOWN"\nexport CUPCAKE_SIGNAL_CI_VERDICT="$verdict"\n'
                              'python3 "$root/scripts/cupcake_stop_signal.py" cupcake_w stop_signal 2>/dev/null || true\n')
        case("a runner call after a bash prelude lifts", "cupcake_w" in signal_body(prelude_sh).co_consts, True)
        heredoc_sh = Path(tmp, "h.sh")
        heredoc_sh.write_text("python3 - <<'PY' 2>/dev/null || true\nPAT = r\"python3 - <<'PY'\"\nprint(PAT)\nPY\n")
        captured = io.StringIO()
        real, sys.stdout = sys.stdout, captured
        try:
            exec(signal_body(heredoc_sh), {"__name__": "__main__"})
        finally:
            sys.stdout = real
        case("a heredoc quoted inside the body lifts as one", captured.getvalue(), "python3 - <<'PY'\n")
        case("run_raw keeps a raise as a verdict", run_raw(compile("print('x')\nraise KeyError", "t", "exec")),
             "x\n\n<raised KeyError>")

    # Each verdict on a halting line, an exempt line and a stranger's line.
    samples = [
        (admission_verdict, "ADMISSIONFACTS|admission=x|dilution=y|kind=excuse", [("excuse", "halt")]),
        (admission_verdict, "ADMISSIONFACTS|admission=x|dilution=y|solicited=1", []),
        (challenged_verdict, "CHALLENGEFACTS|defence=a|challenge=b", [("defence", "halt")]),
        (challenged_verdict, "CHALLENGEFACTS|pivot=a", [("pivot", "halt")]),
        (challenged_verdict, "CHALLENGEFACTS|pivot=a|changed=1", []),
        (deferred_evidence_verdict, "DEFERFACTS|deferral=log", [("deferral", "halt")]),
        (deferred_evidence_verdict, "DEFERFACTS|deferral=log|future=1", []),
        (deferred_offer_verdict, "DEFEROFFERFACTS|offer=x|destructive=0", [("offer", "halt")]),
        (deferred_offer_verdict, "DEFEROFFERFACTS|offer=x|destructive=1", []),
        (described_next_step_verdict, "NEXTSTEPFACTS|nextstep=x", [("nextstep", "halt")]),
        (described_next_step_verdict, "NEXTSTEPFACTS|nextstep=x|carried=1", []),
        (future_commitment_verdict, "FUTUREFACTS|commit=x", [("commit", "halt")]),
        (future_commitment_verdict, "FUTUREFACTS|delegation=x|commit=y|acted=1", [("delegation", "halt")]),
        (narrated_verdict, "NARRATIONFACTS|narration=x", [("work", "halt")]),
        (narrated_verdict, "NARRATIONFACTS|narration=x|banner=1", []),
        (GUARDS["unexecuted-promise"].verdict, "anything", [("promise", "halt")]),
        (GUARDS["unexecuted-promise"].verdict, "", []),
        (GUARDS["ask-without-receiver"].verdict, "ASKNORECEIVER:please run", [("ask", "halt")]),
        (idle_hold_verdict, "VERBOSEPAUSE: x\nUNNAMED: y", [("VERBOSEPAUSE+UNNAMED", "halt")]),
        (diagnosis_verdict, "DIAGFACTS|promise=Fixing it|edited=1", [("promissory", "exempt-edited")]),
        (diagnosis_verdict, "DIAGFACTS|handback=nothing needed|handbackkind=a|didwork=1",
         [("handback", "exempt-delivered")]),
        (diagnosis_verdict, "DIAGFACTS|handback=say the word", [("handback", "halt")]),
        (diagnosis_verdict, "DIAGFACTS|unfixed=left it|diagnosis=d", [("unfixed", "yield-diagnosis")]),
        (diagnosis_verdict, "DIAGFACTS|unfixed=left it|diagnosis=d|asked=1", [("unfixed", "halt")]),
        (diagnosis_verdict, "DIAGFACTS|unchecked=c|edited=1", [("unchecked", "halt")]),
        (diagnosis_verdict, "OTHER|promise=x", []),
    ]
    for verdict, out, want in samples:
        got = [(a, k) for a, k, _ in verdict(out)]
        case(f"{verdict.__name__}({out!r})", got == want, got)

    # Boundaries: a prompt, an interrupted turn, harness bookkeeping, a tool result, the end.
    def user(text):
        return json.dumps({"type": "user", "message": {"content": text}})

    def said(text):
        return json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})

    lines = [
        user("go"),                                                           # 0
        said("done"),                                                         # 1
        user("next"),                                                         # 2 boundary
        said("half"),                                                         # 3
        user("[Request interrupted by user]"),                                # 4 prompt, not a turn end
        user("again"),                                                        # 5 after an interrupt
        said("ok"),                                                           # 6
        user("<task-notification>x</task-notification>"),                     # 7 bookkeeping
        json.dumps({"type": "user", "message": {"content": [{"type": "tool_result", "content": "r"}]}}),  # 8
        user("last"),                                                         # 9 boundary
    ]
    case("prompt boundaries", boundaries(lines, "prompts") == [0, 2, 4, 5, 7, 9, 10], boundaries(lines, "prompts"))
    # 5 follows an interrupt with no prose since, so the turn before it never stopped; 10 is the end.
    case("ended boundaries", boundaries(lines, "ended") == [2, 9, 10], boundaries(lines, "ended"))

    # The diff names appearing, vanishing and changed hits.
    with tempfile.TemporaryDirectory() as tmp:
        a = {"boundaries": 2, "hits": {"s:1": {"arm": "x", "kind": "halt", "out": "a"},
                                      "s:2": {"arm": "x", "kind": "halt", "out": "b"}}}
        b = {"boundaries": 3, "hits": {"s:2": {"arm": "x", "kind": "halt", "out": "c"},
                                      "s:3": {"arm": "x", "kind": "halt", "out": "d"}}}
        Path(tmp, "a.json").write_text(json.dumps(a))
        Path(tmp, "b.json").write_text(json.dumps(b))
        captured = io.StringIO()
        real, sys.stdout = sys.stdout, captured
        try:
            diff(str(Path(tmp, "a.json")), str(Path(tmp, "b.json")))
        finally:
            sys.stdout = real
        text = captured.getvalue()
        for want in ("hits: 2 -> 2", "no longer hits  s:1", "now hits        s:3", "changed         s:2"):
            case(f"diff says {want!r}", want in text, text)

    # paragraphs: interleaved one-liners are one paragraph per run, a real essay is several.
    turn = scan.Turn()
    turn.blocks = [("text", "Now let me check X."), ("tool", {}), ("text", "One.\n\nTwo.\n\nThree.")]
    whole, max_run, closing = paragraph_scores(turn)
    case("paragraph scores", (whole, max_run, closing) == (4, 3, 3), (whole, max_run, closing))

    for f in failures:
        print(f"FAIL {f}")
    print("selftest: " + ("FAILED" if failures else "ok") + f" ({len(failures)} failure(s))")
    return 1 if failures else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("guard", nargs="?", help="a guard from --list, or `paragraphs`")
    ap.add_argument("transcripts", nargs="*")
    ap.add_argument("--list", action="store_true", help="the guards and how each replays")
    ap.add_argument("--limit", type=int, help="newest transcripts to read (default per guard)")
    ap.add_argument("--all", action="store_true", help="read every transcript")
    ap.add_argument("--window", type=int, default=WINDOW, help=f"window mode: events before a boundary (default {WINDOW})")
    ap.add_argument("--fast", action="store_true", help="window mode: run the signal in this process")
    ap.add_argument("--arm", help="report only this arm (diagnosis: promissory, unread, handback, ...)")
    ap.add_argument("--raw-only", action="store_true", help="deferred-evidence-read: skip the sibling arm")
    ap.add_argument("--live", choices=("transcript", "off"), default="transcript",
                    help="idle-hold: stand in what ran from the transcript, or nothing")
    ap.add_argument("--signal", type=Path,
                    help="replay this copy of the guard's signal instead (an older one, for a --diff)")
    ap.add_argument("--examples", type=int, default=6, help="paragraphs: example rows per list")
    ap.add_argument("--signals", help="raw: comma-separated signal files under .cupcake/signals")
    ap.add_argument("--root", type=Path, help="raw: run another checkout's signals and helpers")
    ap.add_argument("--per", type=int, default=0, help="raw: only the last N boundaries of each transcript")
    ap.add_argument("--out", help="write {guard, boundaries, seconds, errors, hits} here as JSON")
    ap.add_argument("--diff", nargs=2, metavar=("OLD", "NEW"), help="compare two --out files")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()

    if args.selftest:
        return selftest()
    if args.diff:
        return diff(*args.diff)
    if args.list or not args.guard:
        for name, guard in GUARDS.items():
            default = "all" if guard.limit is None else guard.limit
            print(f"  {name:24} {guard.mode:6} {guard.boundaries:7} newest {default:>3}  {guard.signal}"
                  + (f"  ({guard.note})" if guard.note else ""))
        print(f"  {'paragraphs':24} wall-of-text counting schemes, newest 6")
        print(f"  {'raw':24} window  prompts newest  10  every --signals output, verbatim, for a --diff")
        return 0 if args.list else 2
    if args.guard == "paragraphs":
        paths = args.transcripts or default_transcripts(None if args.all else (args.limit or 6))
        return paragraphs(paths, args.examples)
    if args.guard == "raw":
        if not args.signals:
            ap.error("raw needs --signals")
        signal_dir = use_root(args.root) if args.root else SIGNALS
        names = [s if s.endswith(".sh") else s + ".sh" for s in args.signals.split(",") if s]
        paths = args.transcripts or default_transcripts(None if args.all else (args.limit or 10))
        started = time.monotonic()
        result = replay_raw(names, signal_dir, paths, args.window, args.per)
        result = {"guard": "raw", **result, "seconds": round(time.monotonic() - started, 1)}
        if args.out:
            Path(args.out).write_text(json.dumps(result, indent=1) + "\n", encoding="utf-8")
        print(f"raw: {result['boundaries']} boundaries, {len(result['hits'])} outputs, {result['seconds']} s")
        return 0
    guard = GUARDS.get(args.guard)
    if guard is None:
        ap.error(f"unknown guard {args.guard!r}; --list names them")
    if args.signal:
        # `SIGNALS` / an absolute path is that path, so the runners need no other change.
        guard = dataclasses.replace(guard, signal=str(args.signal.resolve()))
    paths = args.transcripts or default_transcripts(None if args.all else (args.limit or guard.limit))
    if not paths:
        print("no transcripts found to replay", file=sys.stderr)
        return 1
    started = time.monotonic()
    if guard.mode == "whole":
        result = replay_whole(guard, paths, args.live)
    else:
        result = replay_window(guard, paths, args.window, args.fast, args.raw_only)
    result = {"guard": args.guard, **result, "seconds": round(time.monotonic() - started, 1)}
    if args.out:
        Path(args.out).write_text(json.dumps(result, indent=1) + "\n", encoding="utf-8")
    summarize(args.guard, result, args.arm)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
