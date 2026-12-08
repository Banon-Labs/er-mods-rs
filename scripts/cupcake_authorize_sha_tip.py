#!/usr/bin/env python3
"""Classifier for the authorize_sha_not_a_tip Stop guard: a closing message that hands the user
`authorize <sha>` must name a sha that is a prefix of the tip of a local branch.

    python3 scripts/cupcake_authorize_sha_tip.py --selftest

The incident: a closing message handed the user `authorize e4c790bf1ac9ab5b5b0f47b0b0b3e3baa7e7c0c4`
for a branch whose tip was e4c790bfda34632b5d83c8395f6e5c505f4a6a99. The agent
wrote the full sha out from the 8-character prefix it had seen instead of running `git rev-parse`,
so every character after the prefix was invented. The push guard (git_block_any_push.rego over
scripts/cupcake_push_authorization.py) pays for a push only when the sha is a prefix of the
branch's local tip, so the pasted reply would have been refused and the user's authorization spent
on nothing.

What it reads: the closing prose run of the last turn (`Turn.text_runs[-1]`), and every
`authorize <7..40 hex digits>` in it, matched exactly as no_authorize_without_run_stamp's signal
matches them. `authorize commit` holds no hex sha and is never matched. A message with no
`authorize` token returns before git runs.

What it measures: the tips of every local branch, `git for-each-ref refs/heads`, in the event's
`cwd` and in this checkout's repository. Linked worktrees share one ref store, so that covers
every worktree. A sha that is a prefix of no tip is reported. When no git call answers, nothing is
reported (fail-open).

Output, one line, or nothing:

    AUTHSHANOTIP:<sha>[ <sha>...]\t<nearest branch>\t<its tip>

The nearest branch is the one whose tip shares the longest leading run of hex digits with the
first unmatched sha, when that run is at least 7 long: the branch the phrase was most likely meant
for. Both fields are empty otherwise.

Test seam: `CUPCAKE_AUTHORIZE_BRANCH_TIPS_OVERRIDE` replaces the git reads with text in the shape
`git for-each-ref --format='%(objectname) %(refname:short)'` prints. Only the regression tests set
it; the Stop hook's environment is Claude Code's, which the agent cannot write.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys

TAG = "AUTHSHANOTIP:"
OVERRIDE_ENV = "CUPCAKE_AUTHORIZE_BRANCH_TIPS_OVERRIDE"
#: The shortest sha the push guard accepts, and the shortest shared run that names a nearest branch.
MIN_SHA = 7
#: At most this many shas are judged per message.
MAX_SHAS = 8
GIT_SECONDS = 2.0

# `authorize`, then spaces or the punctuation a code span or emphasis puts between the word and the
# sha, then 7..40 hex digits ending on a word boundary. The same pattern as
# .cupcake/signals/last_assistant_authorize_without_run_stamp.sh.
AUTH_RE = re.compile(r"\bauthorize[\s`'\"*:]+([0-9a-fA-F]{7,40})(?![0-9A-Za-z])", re.IGNORECASE)

# Variables that pin git to one repository whatever `-C` says (set when the hook runs under a git
# hook, a pre-push test run for one).
GIT_PINS = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_COMMON_DIR", "GIT_PREFIX",
            "GIT_NAMESPACE", "GIT_CEILING_DIRECTORIES")


def asked_shas(closing: str) -> list[str]:
    """Every distinct sha the message hands over as `authorize <sha>`, lowercased, in order."""
    if "authorize" not in (closing or "").lower():
        return []
    out: list[str] = []
    for m in AUTH_RE.finditer(closing):
        sha = m.group(1).lower()
        if sha not in out:
            out.append(sha)
    return out[:MAX_SHAS]


def parse_refs(text: str) -> dict[str, str]:
    """`{branch: full tip}` from `%(objectname) %(refname:short)` lines."""
    tips: dict[str, str] = {}
    for line in (text or "").splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) == 2 and re.fullmatch(r"[0-9a-fA-F]{40,64}", parts[0]):
            tips.setdefault(parts[1].strip(), parts[0].lower())
    return tips


def read_tips(dirs: list[str]) -> dict[str, str] | None:
    """The local branch tips of the repositories `dirs` belong to, or None when git answered for
    none of them."""
    override = os.environ.get(OVERRIDE_ENV)
    if override is not None:
        return parse_refs(override)
    env = {k: v for k, v in os.environ.items() if k not in GIT_PINS}
    tips: dict[str, str] = {}
    answered = False
    for directory in dirs:
        if not directory or not os.path.isdir(directory):
            continue
        try:
            proc = subprocess.run(
                ["git", "-C", directory, "for-each-ref", "--format=%(objectname) %(refname:short)",
                 "refs/heads"],
                capture_output=True, text=True, timeout=GIT_SECONDS, env=env,
            )
        except (OSError, subprocess.SubprocessError):
            continue
        if proc.returncode != 0:
            continue
        answered = True
        for branch, tip in parse_refs(proc.stdout).items():
            tips.setdefault(branch, tip)
    return tips if answered else None


def _shared(a: str, b: str) -> int:
    n = 0
    for x, y in zip(a, b):
        if x != y:
            break
        n += 1
    return n


def judge(closing: str, tips: dict[str, str] | None) -> tuple[list[str], str, str] | None:
    """(unmatched shas, nearest branch, its tip) when an `authorize <sha>` in `closing` is a prefix
    of no tip in `tips`; None when every sha matches, none is asked for, or `tips` is None."""
    shas = asked_shas(closing)
    if not shas or tips is None:
        return None
    heads = set(tips.values())
    bad = [s for s in shas if not any(t.startswith(s) for t in heads)]
    if not bad:
        return None
    branch, tip, best = "", "", MIN_SHA - 1
    for name in sorted(tips):
        n = _shared(bad[0], tips[name])
        if n > best:
            branch, tip, best = name, tips[name], n
    return bad, branch, tip


def facts_line(verdict: tuple[list[str], str, str]) -> str:
    bad, branch, tip = verdict
    fields = [" ".join(bad), branch, tip]
    return TAG + "\t".join(f.replace("\t", " ").replace("\n", " ") for f in fields)


def _event_cwd() -> str:
    try:
        event = json.loads(os.environ.get("CUPCAKE_SIGNAL_EVENT") or "{}")
    except ValueError:
        return ""
    cwd = event.get("cwd") if isinstance(event, dict) else None
    return cwd if isinstance(cwd, str) else ""


def stop_signal(hook) -> None:
    """The `last_assistant_authorize_sha_tip` signal, run by scripts/cupcake_stop_signal.py."""
    turn = hook.turn
    if turn is None or not turn.text_runs:
        return
    closing = turn.text_runs[-1]
    if not asked_shas(closing):
        return
    repo_root = os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT") or os.path.dirname(
        os.path.dirname(os.path.abspath(__file__)))
    verdict = judge(closing, read_tips([_event_cwd(), repo_root]))
    if verdict is not None:
        print(facts_line(verdict))


# --- selftest -----------------------------------------------------------------------------------


def selftest() -> int:
    import shutil
    import tempfile
    from pathlib import Path

    failures: list[str] = []

    def case(label: str, got: object, want: object) -> None:
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    real = "e4c790bfda34632b5d83c8395f6e5c505f4a6a99"
    fake = "e4c790bf1ac9ab5b5b0f47b0b0b3e3baa7e7c0c4"
    tips = {"chore/cleanup-wave2": real, "main": "0" * 40}

    # The classifier on fixed messages.
    case("the incident: a full sha invented from an 8-character prefix",
         judge(f"Reply with:\n\nauthorize {fake}", tips), ([fake], "chore/cleanup-wave2", real))
    case("the real tip, written whole", judge(f"authorize {real}", tips), None)
    case("a prefix of the real tip", judge("reply `authorize e4c790bfda34`", tips), None)
    case("the shortest prefix the push guard takes", judge("authorize e4c790b", tips), None)
    case("uppercase hex is the same sha", judge(f"authorize {real.upper()}", tips), None)
    case("`authorize commit` holds no sha", judge("authorize commit", {}), None)
    case("six hex digits are not a sha", judge("authorize e4c790", {}), None)
    case("a 41-digit run is not a sha", judge("authorize " + real + "a", {}), None)
    case("no authorize token", judge(f"The tip is {fake}.", tips), None)
    case("git unavailable: allow", judge(f"authorize {fake}", None), None)
    case("one good and one bad sha: only the bad one is reported, no near branch",
         judge(f"authorize {real}\nauthorize 1234567abcdef", tips), (["1234567abcdef"], "", ""))
    case("the nearest branch is the longest shared run",
         judge("authorize e4c790bfd000", {"a": "e4c790b" + "0" * 33, "b": real}),
         (["e4c790bfd000"], "b", real))
    case("a shared run under 7 names no branch",
         judge("authorize e4c79aaaaaaa", tips), (["e4c79aaaaaaa"], "", ""))
    case("the facts line", facts_line(([fake, "1234567"], "chore/cleanup-wave2", real)),
         f"{TAG}{fake} 1234567\tchore/cleanup-wave2\t{real}")
    case("parse_refs skips lines that are not refs",
         parse_refs(f"{real} chore/x\nnot a line\n{'1' * 40} main\n"),
         {"chore/x": real, "main": "1" * 40})

    # The git reader, against a throwaway repository with a linked worktree.
    if shutil.which("git") is None:
        failures.append("git is not installed, so the reader cases cannot run")
    else:
        saved = os.environ.pop(OVERRIDE_ENV, None)
        try:
            with tempfile.TemporaryDirectory(prefix="authorize-sha-tip-") as tmp:
                repo, linked = Path(tmp, "repo"), Path(tmp, "linked")
                env = {k: v for k, v in os.environ.items() if k not in GIT_PINS}

                def git(*args: str, cwd: Path = repo) -> str:
                    return subprocess.run(["git", "-c", "core.hooksPath=/dev/null", *args], cwd=cwd,
                                          capture_output=True, text=True, check=True, timeout=10,
                                          env=env).stdout.strip()

                repo.mkdir()
                git("init", "-q", "-b", "main", ".")
                git("config", "user.email", "selftest@example.invalid")
                git("config", "user.name", "selftest")
                git("config", "commit.gpgsign", "false")
                git("commit", "-q", "--allow-empty", "-m", "base")
                main_tip = git("rev-parse", "refs/heads/main")
                git("worktree", "add", "-q", "-b", "feat/side", str(linked))
                git("commit", "-q", "--allow-empty", "-m", "side", cwd=linked)
                side_tip = git("rev-parse", "refs/heads/feat/side")
                got = read_tips([str(repo)])
                case("the reader sees every local branch, a linked worktree's included",
                     got, {"main": main_tip, "feat/side": side_tip})
                case("... from the linked worktree too", read_tips([str(linked)]), got)
                case("a branch committed in a linked worktree passes from the main checkout",
                     judge(f"authorize {side_tip}", read_tips([str(repo)])), None)
                forged = side_tip[:8] + ("0" if side_tip[8] != "0" else "1") + side_tip[9:]
                case("its tip with one digit past the prefix changed halts",
                     judge(f"authorize {forged}", read_tips([str(repo)])),
                     ([forged], "feat/side", side_tip))
                case("a directory outside any repository: git answers nothing, allow",
                     read_tips([tmp]), None)
                case("no directory at all: allow", read_tips(["", str(Path(tmp, "gone"))]), None)
                os.environ[OVERRIDE_ENV] = f"{real} chore/cleanup-wave2\n"
                case("the override replaces git", read_tips([str(repo)]), {"chore/cleanup-wave2": real})
        finally:
            os.environ.pop(OVERRIDE_ENV, None)
            if saved is not None:
                os.environ[OVERRIDE_ENV] = saved

    # The signal through the shared runner, on a transcript and a hook event.
    root = Path(__file__).resolve().parents[1]
    signal = root / ".cupcake" / "signals" / "last_assistant_authorize_sha_tip.sh"
    if not signal.is_file():
        failures.append(f"missing signal script {signal}")
    else:
        with tempfile.TemporaryDirectory(prefix="authorize-sha-tip-signal-") as tmp:
            def run(text: str, override: str | None) -> str:
                transcript = Path(tmp, "t.jsonl")
                transcript.write_text(
                    json.dumps({"type": "user", "message": {"content": "push it"}}) + "\n"
                    + json.dumps({"type": "assistant",
                                  "message": {"content": [{"type": "text", "text": text}]}}) + "\n",
                    encoding="utf-8")
                env = {k: v for k, v in os.environ.items() if k != OVERRIDE_ENV}
                if override is not None:
                    env[OVERRIDE_ENV] = override
                event = {"hook_event_name": "Stop", "transcript_path": str(transcript), "cwd": tmp}
                proc = subprocess.run(["bash", str(signal)], input=json.dumps(event), text=True,
                                      capture_output=True, timeout=20, env=env)
                return proc.stdout.strip()

            refs = f"{real} chore/cleanup-wave2\n"
            case("signal: the invented sha halts",
                 run(f"Unpushed on chore/cleanup-wave2.\n\nauthorize {fake}", refs),
                 f"{TAG}{fake}\tchore/cleanup-wave2\t{real}")
            case("signal: the real tip passes", run(f"authorize {real}", refs), "")
            case("signal: a prefix of the real tip passes", run("authorize `e4c790bfda34`", refs), "")
            case("signal: `authorize commit` is untouched", run("authorize commit", refs), "")

    for failure in failures:
        print(f"FAIL {failure}")
    print("cupcake_authorize_sha_tip selftest: " + ("ok" if not failures else f"{len(failures)} failure(s)"))
    return 1 if failures else 0


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    sys.exit(0)
