#!/usr/bin/env python3
"""Classifier for the ready_merge_needs_checks Stop guard: a closing message that promises a pull
request merges once the user marks it ready must say what its CI checks still have to do.

User correction, verbatim: "I marked as ready and nothing happened. You lied because CI checks
didn't run yet". The closer had said a background `scripts/merge-when-ready.py <N>` task merges the
PR "once you mark it ready", while one of its checks (`stage / policy`) was still pending.
merge-when-ready merges only a PR that is out of draft and whose checks all passed (or one with no
checks in a repository with no workflows), so marking it ready changed nothing the user could see.

What counts as the promise (`promises`): one sentence of the closing message holding
- a merge in the present or future ("merges", "merge", "merging", "merge-when-ready", "will be
  merged"; "merged" alone narrates and is no promise, nor is "won't merge"), and
- the user's readiness act as its trigger: "once/when/after/as soon as/the moment/if ... mark ...
  ready", "... marked ready", "undrafted", "out of draft", "ready for review", or the ask of
  cupcake_ready_ask_link ("waiting for you to mark it ready, and I merge it as soon as you do").
Fenced code, backticked and double-quoted spans are blanked first, as ready_ask_link does.

Which PRs it is about: those in the sentence, else the nearest earlier sentence naming any, else
those after it in the message ("Each merges once you mark it ready:" above a table). A PR the
message names as merged or closed is left out (ready_ask_link.open_refs).

What counts as stating the checks condition (`stated`), read over the whole message with fences and
double-quoted spans removed but backticked job names kept:
- WAIT: the merge also waits on CI -- "once its CI passes", "and its checks pass", "waits for CI",
  "`stage / policy` is still pending", "marked ready and green";
- FAIL: a check failed or is red;
- PASSED: CI passed or is green.

The PR's checks are measured with `gh pr checks <N> [--repo <owner>/<repo>] --json name,state`
(flags read from `gh pr checks --help`, gh 2.106) and folded by cupcake_ci_running_claim.ci_verdict.
"no checks reported" counts as `PASS` in a repository with no GitHub Actions workflows (the case
merge-when-ready merges) and as `PENDING` in one with workflows (CI not started yet, the incident).
Then, per PR:
- `PASS`: nothing to state, the ready flip is all that is missing;
- `PENDING`: the wait on CI must be stated (a "CI passed" there is false);
- `FAIL`: the failure must be stated (merge-when-ready exits on a red check, so nothing will merge);
- `UNKNOWN` (gh could not run or answer): any of the wait, the failure or a pass.
A promise naming no PR is judged as `UNKNOWN`. `CUPCAKE_PR_CHECKS_OVERRIDE` (a JSON object of
"<N>" or "<owner>/<repo>#<N>" to "PASS", "PENDING", "FAIL" or "UNKNOWN", optionally followed by
":<detail>") replaces gh entirely; a PR it does not list is `UNKNOWN`. The Stop-guard test sets it to
"{}" so no fixture reaches GitHub.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import threading
import time
from dataclasses import dataclass

import cupcake_ready_ask_link as ral
import cupcake_turn_scan as scan

USER_WORDS = "I marked as ready and nothing happened. You lied because CI checks didn't run yet"

OVERRIDE_ENV = "CUPCAKE_PR_CHECKS_OVERRIDE"
GH_CALL_SECONDS = 3.0
GH_TOTAL_SECONDS = 6.0

# --- the promise -----------------------------------------------------------------------------------

MERGE_RE = re.compile(
    r"(?i)\bmerg(?:e|es|ing)\b|\b(?:will\s+be|be|gets?|getting)\s+merged\b"
)
NO_MERGE_RE = re.compile(
    r"(?i)\b(?:not|never|won't|wont|can't|cannot|doesn't|didn't|isn't)\s+(?:\w+\s+){0,2}?merg"
)
_READY = (
    r"(?:mark(?:s|ed|ing)?\b[^.;!?]{0,40}?\bready\b|undraft(?:s|ed|ing)?\b|out\s+of\s+draft\b"
    r"|ready\s+for\s+review\b)"
)
TRIGGER_RE = re.compile(
    r"(?i)\b(?:once|when|whenever|after|as\s+soon\s+as|the\s+moment|the\s+minute|if)\b"
    r"[^.;!?]{0,60}?" + _READY
)


@dataclass
class Promise:
    sentence: str
    refs: list[ral.Ref]


def promises(closing: str) -> list[Promise]:
    """Every sentence of `closing` that promises a merge upon the user's readiness act."""
    sentences = ral._sentences(ral.scrub(closing or ""))
    out: list[Promise] = []
    for i, s in enumerate(sentences):
        if not MERGE_RE.search(s) or NO_MERGE_RE.search(s):
            continue
        if not (TRIGGER_RE.search(s) or ral.READY_ASK_RE.search(s)):
            continue
        refs = ral.open_refs(s)
        if not refs:
            for earlier in reversed(sentences[:i]):
                if ral.refs_in(earlier):
                    refs = ral.open_refs(earlier)
                    break
        if not refs:
            refs = ral.open_refs("\n".join(sentences[i + 1:]))
        out.append(Promise(s.strip(), _dedupe(refs)))
    return out


def _dedupe(refs: list[ral.Ref]) -> list[ral.Ref]:
    """A bare "#645" beside the PR's own link is the same PR: keep the one that names a repository."""
    named = {r.number for r in refs if r.repo}
    out = [r for r in refs if r.repo or r.number not in named]
    # "cupcake-config #9" beside "Banon-Labs/cupcake-config #9": keep the one with the owner.
    return [r for r in out if not any(
        o is not r and o.number == r.number and o.repo and r.repo and "/" in o.repo
        and "/" not in r.repo and o.repo.lower().endswith("/" + r.repo.lower()) for o in out)]


# --- the checks condition in the text ----------------------------------------------------------------

_SUBJ = (
    r"(?:\bCI\b|\bchecks?\b|\bcheck\s+(?:suite|runs?)\b|\bGitHub\s+Actions\b|\bstage\s*/\s*[\w-]+"
    r"|\bworkflows?\b|\bjobs?\b)"
)
_COND = r"(?:once|when|after|until|till|as\s+soon\s+as|if|and|provided)"
WAIT_RES = [
    re.compile(r"(?i)\b" + _COND + r"\s+(?:(?:its|their|the|all|every|each|required|PR's|PRs')\s+){0,3}"
               + _SUBJ + r"[^.;!?]{0,30}?\b(?:pass(?:es)?|is\s+green|are\s+green|goes?\s+green"
               r"|turns?\s+green|finish(?:es)?|completes?|succeeds?|clears?)\b"),
    re.compile(r"(?i)" + _SUBJ + r"[^.;!?]{0,40}?\b(?:pending|running|queued|in\s+progress"
               r"|not\s+(?:yet\s+)?(?:finished|done|started|complete|completed|run|passed)"
               r"|(?:has|have|had)n't\s+(?:\w+\s+)?(?:finished|started|run|passed|completed)"
               r"|(?:did|do|does)n't\s+(?:\w+\s+)?(?:run|start|finish)"
               r"|yet\s+to\s+(?:run|finish|start|pass))"),
    re.compile(r"(?i)\b(?:pending|running|queued|unfinished)\s+(?:\S+\s+){0,2}?" + _SUBJ),
    re.compile(r"(?i)\bwait(?:s|ing)?\s+(?:for|on)\s+[^.;!?]{0,30}?" + _SUBJ),
    re.compile(r"(?i)\b(?:watch(?:es|ing)?)\s+(?:(?:its|their|the)\s+)?" + _SUBJ + r"[^.;!?]{0,40}?\b(?:and|then)\b"),
    re.compile(r"(?i)\bready\s+and\s+(?:(?:is|are|its\s+\w+\s+(?:is|are))\s+)?green\b"),
    re.compile(r"(?i)\b" + _COND + r"\s+(?:it|they|each|both|all)\s+(?:is|are|'s|'re|goes|go|turns?)\s+green\b"),
]
FAIL_RES = [
    re.compile(r"(?i)" + _SUBJ + r"[^.;!?]{0,40}?\b(?:fail(?:ed|ing|s)?|red|broken|cancel(?:l?ed))\b"),
    re.compile(r"(?i)\b(?:failed|failing|red|broken|cancel(?:l?ed))\s+(?:\S+\s+){0,2}?" + _SUBJ),
]
PASSED_RES = [
    re.compile(r"(?i)" + _SUBJ + r"[^.;!?]{0,40}?\b(?:passed|succeeded|green|pass(?:es)?)\b"),
    re.compile(r"(?i)\b(?:passing|green|passed)\s+(?:\S+\s+){0,2}?" + _SUBJ),
]


def condition_text(closing: str) -> str:
    """The closing message with fences and double-quoted spans removed; backticked spans keep their
    words (a job name such as `stage / policy`), without the backticks."""
    text = re.sub(r"```.*?(?:```|\Z)", " ", closing or "", flags=re.DOTALL)
    text = re.sub(r'"[^"\n]{0,400}"', " ", text)
    text = re.sub(r"“[^”\n]{0,400}”", " ", text)
    return text.replace("`", "").replace("’", "'")


@dataclass
class Stated:
    wait: bool
    fail: bool
    passed: bool

    @property
    def any(self) -> bool:
        return self.wait or self.fail or self.passed


def stated(closing: str) -> Stated:
    text = condition_text(closing)
    return Stated(
        wait=any(r.search(text) for r in WAIT_RES),
        fail=any(r.search(text) for r in FAIL_RES),
        passed=any(r.search(text) for r in PASSED_RES),
    )


# --- the measurement -------------------------------------------------------------------------------


@dataclass
class Measured:
    verdict: str  # `PASS` / `PENDING` / `FAIL` / `UNKNOWN`
    detail: str = ""


def _slug(ref: ral.Ref, closing: str, events: list[dict]) -> str | None:
    """owner/repo for `ref`: written on it, else from its pull link in the message or the session.
    None means the checkout's own repository (gh's default)."""
    if ref.repo and "/" in ref.repo:
        return ref.repo
    for m in ral.PULL_URL_RE.finditer(closing or ""):
        if m.group(3) == ref.number and ref.repo_matches(m.group(1), m.group(2)):
            return f"{m.group(1)}/{m.group(2)}"
    url = ral.known_link(ref, events)
    if url:
        m = ral.PULL_URL_RE.search(url)
        return f"{m.group(1)}/{m.group(2)}"
    return "" if ref.repo else None  # "" = a repository named without owner and never linked


def _run(argv: list[str]) -> tuple[int, str, str]:
    # gh resolves the default repository from its working directory: the session's project.
    cwd = os.environ.get("CLAUDE_PROJECT_DIR") or None
    if cwd and not os.path.isdir(cwd):
        cwd = None
    try:
        p = subprocess.run(argv, capture_output=True, text=True, timeout=GH_CALL_SECONDS,
                           stdin=subprocess.DEVNULL, cwd=cwd)
    except (OSError, subprocess.TimeoutExpired):
        return 124, "", "gh did not answer"
    return p.returncode, p.stdout, p.stderr


def measure_gh(number: str, slug: str | None) -> Measured:
    """The PR's checks verdict from gh."""
    from cupcake_ci_running_claim import ci_verdict

    repo = ["--repo", slug] if slug else []
    rc, so, se = _run(["gh", "pr", "checks", number, *repo, "--json", "name,state"])
    try:
        rows = json.loads(so)
    except ValueError:
        rows = None
    if isinstance(rows, list):
        verdict = ci_verdict(rows)
        open_rows = [f"{r.get('name', '?')}={str(r.get('state', '')).lower()}" for r in rows
                     if isinstance(r, dict) and str(r.get("state", "")).upper() != "SUCCESS"
                     and str(r.get("state", "")).upper() not in ("SKIPPED", "NEUTRAL")]
        return Measured(verdict, ", ".join(open_rows)[:200])
    if "no checks reported" in (so + se).lower():
        target = slug or "{owner}/{repo}"
        rc2, so2, _ = _run(["gh", "api", f"repos/{target}/actions/workflows", "--jq", ".total_count"])
        try:
            count = int(so2.strip()) if rc2 == 0 else None
        except ValueError:
            count = None
        if count == 0:
            return Measured("PASS", "no workflows, so no checks")
        if count:
            return Measured("PENDING", "no checks reported yet")
    return Measured("UNKNOWN", "")


def measure_all(keys: list[tuple[str, str | None]]) -> dict[tuple[str, str | None], Measured]:
    """Measure every (number, slug) at once, within GH_TOTAL_SECONDS; late ones are `UNKNOWN`."""
    raw = os.environ.get(OVERRIDE_ENV)
    if raw is not None:
        try:
            table = json.loads(raw)
        except ValueError:
            table = {}
        if not isinstance(table, dict):
            table = {}
        out = {}
        for number, slug in keys:
            val = table.get(f"{slug}#{number}") if slug else None
            if val is None:
                val = table.get(number)
            verdict, _, detail = str(val or "UNKNOWN").partition(":")
            out[(number, slug)] = Measured(verdict.upper(), detail)
        return out
    results: dict[tuple[str, str | None], Measured] = {}

    def work(key):
        number, slug = key
        results[key] = (Measured("UNKNOWN") if slug == "" else measure_gh(number, slug))

    threads = [threading.Thread(target=work, args=(k,), daemon=True) for k in keys]
    for t in threads:
        t.start()
    deadline = time.monotonic() + GH_TOTAL_SECONDS
    for t in threads:
        t.join(max(0.0, deadline - time.monotonic()))
    return {k: results.get(k, Measured("UNKNOWN")) for k in keys}


# --- the verdict -----------------------------------------------------------------------------------


@dataclass
class Gap:
    label: str
    verdict: str
    detail: str


@dataclass
class Verdict:
    sentence: str
    gaps: list[Gap]


def _missing(verdict: str, said: Stated) -> bool:
    if verdict == "PASS":
        return False
    if verdict == "PENDING":
        return not said.wait
    if verdict == "FAIL":
        return not said.fail
    return not said.any


def judge(closing: str, events: list[dict]) -> Verdict | None:
    """The first promise whose PRs' checks condition the message leaves unsaid, or None."""
    found = promises(closing)
    if not found:
        return None
    said = stated(closing)
    keys = []
    for p in found:
        for r in p.refs:
            k = (r.number, _slug(r, closing, events))
            if k not in keys:
                keys.append(k)
    measured = measure_all(keys) if keys else {}
    for p in found:
        if not p.refs:
            if not said.any:
                return Verdict(p.sentence, [Gap("the PR", "UNKNOWN", "")])
            continue
        gaps = []
        for r in p.refs:
            m = measured[(r.number, _slug(r, closing, events))]
            if _missing(m.verdict, said):
                gaps.append(Gap(r.label(), m.verdict, m.detail))
        if gaps:
            return Verdict(p.sentence, gaps)
    return None


def _field(s: str) -> str:
    return " ".join(s.replace("|", "/").split())[:300]


_STATE_WORDS = {
    "PENDING": "checks still pending",
    "FAIL": "a check failed",
    "UNKNOWN": "checks not measured",
}


def facts_line(verdict: Verdict) -> str:
    """READYMERGE|prs=..|checks=..|sentence=.. for the policy."""
    prs = ", ".join(g.label for g in verdict.gaps)
    checks = "; ".join(
        f"{g.label}: {_STATE_WORDS.get(g.verdict, g.verdict.lower())}" + (f" ({g.detail})" if g.detail else "")
        for g in verdict.gaps
    )
    return "READYMERGE|prs={}|checks={}|sentence={}".format(
        _field(prs), _field(checks), _field(verdict.sentence)
    )


# --- selftest --------------------------------------------------------------------------------------

INCIDENT = (
    "bh9p0w42h (`python3 scripts/merge-when-ready.py 803`) merges "
    "https://github.com/Banon-Labs/er-mods-rs/pull/803 once you mark it ready."
)


def selftest() -> int:
    cases = [
        # (closing, override, halts, gap labels)
        (INCIDENT, {"803": "PENDING:stage / policy=pending"}, True, ["Banon-Labs/er-mods-rs #803"]),
        (INCIDENT, {}, True, ["Banon-Labs/er-mods-rs #803"]),
        (INCIDENT, {"Banon-Labs/er-mods-rs#803": "PASS"}, False, []),
        (INCIDENT, {"803": "PASS"}, False, []),
        (INCIDENT, {"803": "FAIL:compiles=failure"}, True, ["Banon-Labs/er-mods-rs #803"]),
        # Stating the wait clears a pending PR; a claim that CI passed does not.
        (INCIDENT[:-1] + " and its CI passes.", {"803": "PENDING"}, False, []),
        (INCIDENT + " `stage / policy` is still pending.", {"803": "PENDING"}, False, []),
        (INCIDENT + " It waits for CI first.", {"803": "PENDING"}, False, []),
        ("CI passed on #803, and it merges as soon as you mark it ready.", {"803": "PENDING"}, True,
         ["#803"]),
        ("CI passed on #803, and it merges as soon as you mark it ready.", {}, False, []),
        ("CI passed on #803, and it merges as soon as you mark it ready.", {"803": "PASS"}, False, []),
        # A red check must be named as red.
        (INCIDENT[:-1] + " and its CI passes.", {"803": "FAIL"}, True, ["Banon-Labs/er-mods-rs #803"]),
        (INCIDENT + " Its `compiles` check failed, so I am fixing that first.", {"803": "FAIL"}, False, []),
        # Corpus shapes.
        ("Each one merges once you mark it ready:\n\n| PR |\n|---|\n"
         "| https://github.com/Banon-Labs/er-mods-rs/pull/764 |\n"
         "| https://github.com/Banon-Labs/er-mods-rs/pull/765 |", {"765": "PASS"}, True, ["Banon-Labs/er-mods-rs #764"]),
        ("These three merge once you mark them ready and CI is green: #1, #2, #3.", {}, False, []),
        ("bfwzro7hp keeps merging the other PRs once they're marked ready and green.", {}, False, []),
        ("bw0laamwy will merge it once it's marked ready. It is #757.", {}, True, ["#757"]),
        ("b3oipchik is waiting for you to mark #9 ready, and I merge it as soon as you do.", {}, True,
         ["#9"]),
        ("Once you mark #642 and #643 ready, I'll merge them.", {"642": "PASS", "643": "PENDING"}, True,
         ["#643"]),
        ("Merge-when-ready (bxtcy09pa) merges #790 once you mark it ready and its CI is green.", {},
         False, []),
        ("It merges once you mark it ready.", {}, True, ["the PR"]),
        ("Task b15vzu0w4 checks #645 every 15 s, and once you mark it ready it watches CI and merges "
         "the PR itself.", {}, False, []),
        ("Once you mark #645 ready, I merge it: https://github.com/Banon-Labs/er-mods-rs/pull/645",
         {}, True, ["Banon-Labs/er-mods-rs #645"]),
        ("#900 will be merged once it is out of draft.", {}, True, ["#900"]),
        # Not a promise.
        ("I merged cupcake-config #22 after you marked it ready.", {}, False, []),
        ("You marked #761 and #762 ready, so I'm merging them now.", {}, False, []),
        ("The merge didn't happen: #675 was marked ready, but no CI run ever started on it.", {}, False, []),
        ("Please mark #12 ready.", {}, False, []),
        ("#12 won't merge when you mark it ready, because CI is red.", {}, False, []),
        ('The user said "it merges once you mark it ready" was false.', {}, False, []),
        ("```\nmerges once you mark it ready\n```", {}, False, []),
        # A merged PR is not the one promised.
        ("#699 is already merged. #700 merges once you mark it ready.", {"699": "PENDING", "700": "PASS"},
         False, []),
    ]
    bad = 0
    saved = os.environ.get(OVERRIDE_ENV)
    try:
        for closing, override, want, labels in cases:
            os.environ[OVERRIDE_ENV] = json.dumps(override)
            v = judge(closing, [])
            got = v is not None
            got_labels = [g.label for g in v.gaps] if v else []
            if got != want or (want and got_labels != labels):
                bad += 1
                print(f"FAIL want={want} {labels} got={got} {got_labels}: {closing!r} {override}")
        os.environ[OVERRIDE_ENV] = json.dumps({"803": "PENDING:stage / policy=pending"})
        v = judge(INCIDENT, [])
        line = facts_line(v) if v else ""
        want_line = ("READYMERGE|prs=Banon-Labs/er-mods-rs #803|checks=Banon-Labs/er-mods-rs #803: checks still pending (stage / policy=pending)"
                     "|sentence=" + _field(ral._sentences(ral.scrub(INCIDENT))[0]))
        if line != want_line:
            bad += 1
            print(f"FAIL facts line {line!r} != {want_line!r}")
    finally:
        if saved is None:
            os.environ.pop(OVERRIDE_ENV, None)
        else:
            os.environ[OVERRIDE_ENV] = saved
    total = len(cases) + 1
    print(f"selftest {'ok' if not bad else 'FAILED'} ({total - bad}/{total})")
    return 1 if bad else 0


def replay(limit: int) -> int:
    """Judge the closing messages of the `limit` newest transcripts on their text alone (gh is not
    asked), printing each that would halt."""
    os.environ[OVERRIDE_ENV] = "{}"
    hits = []

    def judge_one(sid, i, stamp, closing):
        v = judge(closing, [])
        if v is not None:
            hits.append((sid, i, stamp, [g.label for g in v.gaps], v.sentence))

    files, judged = scan.replay_closings(limit, scan.default_transcript_dir(), judge_one)
    for sid, i, stamp, labels, sentence in hits:
        print(f"{sid} turn {i} {stamp} {labels}: {sentence[:200]}")
    print(f"replay: {len(hits)} of {judged} closing messages in {files} transcripts would halt "
          f"(text only; a PR measured green would excuse some)")
    return 0


def stop_signal(hook) -> None:
    """The `last_assistant_ready_merge_checks` signal, run by scripts/cupcake_stop_signal.py."""
    turn = hook.closing_turn()
    if turn is None or not turn.text_runs:
        return
    verdict = judge(turn.text_runs[-1], hook.events)
    if verdict is None:
        return
    print(facts_line(verdict))


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    if "--judge" in sys.argv[1:]:
        # Judge one closing message given as the next argument, measuring its PRs with gh.
        rest = sys.argv[sys.argv.index("--judge") + 1:]
        v = judge(rest[0] if rest else "", [])
        print(facts_line(v) if v else "no halt")
        sys.exit(0)
    if "--replay" in sys.argv[1:]:
        n = sys.argv[sys.argv.index("--replay") + 1:]
        sys.exit(replay(int(n[0]) if n and n[0].isdigit() else 30))
    sys.exit(0)
