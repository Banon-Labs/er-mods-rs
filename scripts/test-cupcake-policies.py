#!/usr/bin/env python3
"""Regression tests for repo-local Cupcake policy decisions."""
from __future__ import annotations

import atexit
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Callable, Sequence
from concurrent.futures import ThreadPoolExecutor, as_completed
from dataclasses import dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO_ROOT / "scripts"))
import cupcake_eval_harness as harness  # noqa: E402  (the engine argv and event shape)
import starved_or_hung  # noqa: E402  (a timed-out eval judged as hung, spinning or starved)

# scripts/check-no-timeouts.py holds every subprocess timeout at or under 30s. This is one window;
# an eval that is runnable but starved of CPU gets more of them (scripts/starved_or_hung.py).
CASE_TIMEOUT_SECONDS = 30

# Every `cupcake eval` runs `opa build -t wasm -O 2` on the rulebook twice (project and global).
# Measured 2026-10-20 with `--trace signals,eval`: 1.18s wall per eval uncached, 0.42s through this
# cache, which compiles once per bundle per run. Keyed on the policy file contents.
OPA_BUILD_CACHE_SHIM = REPO_ROOT / "scripts" / "opa-build-cache.sh"
_REAL_OPA = shutil.which("opa")
_OPA_BUILD_CACHE_DIR = Path(tempfile.mkdtemp(prefix="cupcake-policy-regression-opa-cache-"))
atexit.register(shutil.rmtree, _OPA_BUILD_CACHE_DIR, True)


def cupcake_eval_argv(real_opa: str | None = _REAL_OPA) -> list[str]:
    """The eval command, through the compile cache when there is a real `opa` behind it.

    Without one, cupcake is left to report the missing binary itself rather than the shim
    failing in a way that reads as a policy verdict."""
    use_cache = bool(real_opa) and OPA_BUILD_CACHE_SHIM.is_file()
    return harness.engine_argv(opa_path=OPA_BUILD_CACHE_SHIM if use_cache else None)


class CaseTimedOut(Exception):
    """A case whose eval did not answer: hung, spinning, or starved past its windows.

    `str()` is `starved_or_hung.NoAnswer`'s verdict and the reading behind it."""


class CaseNoVerdict(CaseTimedOut):
    """A case whose eval answered, wrongly, after a signal it read ran out of time.

    Cupcake gives each signal a few seconds (`timeout_seconds` in .cupcake/rulebook.yml, 5 s for a
    discovered one) and then evaluates without it: `worktree_branches` missing is a deny, so the
    `allow-git-c-commit-*-from-main-session` cases came back denied under the policy stage's
    SCHED_IDLE at load 56, with "Signal 'worktree_branches' failed: Signal execution timed out" on
    stderr. `rego_compile_check` out of its own 4.2 s answers `unchecked`, an allow, which only
    cupcake's debug trace shows. Either way the verdict was not computed from the signal, so the
    case is run again rather than reported as a wrong verdict. `signals` names the signals that
    cupcake dropped, for `signal_cost`."""

    def __init__(self, reading: str, signals: tuple[str, ...] = (), event: dict | None = None,
                 env: dict[str, str] | None = None):
        super().__init__(reading)
        self.signals = signals
        self.event = event
        self.env = env


SIGNAL_TIMEOUT_RE = re.compile(r"Signal '([^']+)' failed: Signal execution timed out")
# A signal value in cupcake's debug trace that says the signal ran out of time and judged nothing.
# The trace prints each value Rust-escaped on the line after the signal's name.
UNJUDGED_SIGNAL_RE = re.compile(
    r"^\s+- (?P<name>[\w-]+): .*\n\s+→ \"(?P<value>REGOCHECK\\tunchecked\\t[^\n]*?"
    r"(?:timed out|no time left)[^\n]*)\"$", re.MULTILINE)
# A dropped discovered signal's budget, measured against cupcake 0.5.2 (.cupcake/rulebook.yml).
DISCOVERED_SIGNAL_TIMEOUT_SECONDS = 5.0
_DEBUG_ROOT = Path(tempfile.mkdtemp(prefix="cupcake-policy-regression-debug-"))
atexit.register(shutil.rmtree, _DEBUG_ROOT, True)


def no_verdict_reading(output: str, debug_dir: Path) -> tuple[str, tuple[str, ...]] | None:
    """(what ran out of time, the signals cupcake dropped) when the eval's verdict was reached
    without a signal it read; None when every signal answered."""
    dropped = tuple(dict.fromkeys(SIGNAL_TIMEOUT_RE.findall(output)))
    parts = [f"signal {name} timed out inside cupcake" for name in dropped]
    for trace in sorted(debug_dir.glob("*.txt")) if debug_dir.is_dir() else ():
        text = trace.read_text(encoding="utf-8", errors="replace")
        for match in UNJUDGED_SIGNAL_RE.finditer(text):
            reason = match.group("value").split("\\n", 1)[-1]
            parts.append(f"signal {match.group('name')} answered unchecked ({reason})")
    if not parts:
        return None
    pressure = starved_or_hung.cpu_pressure()
    return "; ".join(parts) + (f", {pressure}" if pressure else ""), dropped


def signal_timeout_seconds(name: str) -> float:
    """The `timeout_seconds` .cupcake/rulebook.yml gives `name`, or a discovered signal's 5 s."""
    try:
        rulebook = (REPO_ROOT / ".cupcake" / "rulebook.yml").read_text(encoding="utf-8")
    except OSError:
        return DISCOVERED_SIGNAL_TIMEOUT_SECONDS
    found = re.search(rf"^  {re.escape(name)}:\n(?:    .*\n)*?    timeout_seconds: ([0-9.]+)", rulebook,
                      re.MULTILINE)
    return float(found.group(1)) if found else DISCOVERED_SIGNAL_TIMEOUT_SECONDS


def signal_cost(name: str, event: dict, env: dict[str, str]) -> str:
    """Run signal `name` on its own on `event`, outside cupcake and its timeout, and say whether
    the time it ran out of inside cupcake was the machine's or its own.

    CPU time, not wall: a starved signal takes long in wall and little in CPU. CPU time is inflated
    by contention too (test-push-authorization-signal.py measured 40% between runs of the same
    work), which is why "regression" needs the CPU alone to reach the whole timeout."""
    import resource

    script = REPO_ROOT / ".cupcake" / "signals" / f"{name}.sh"
    if not script.is_file():
        return f"signal {name}: no {script.name} to run on its own"
    limit = signal_timeout_seconds(name)
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    try:
        result = starved_or_hung.run(["bash", str(script)], input=json.dumps(event), text=True,
                                     env=env, cwd=REPO_ROOT, note=lambda _line: None)
    except starved_or_hung.NoAnswer as exc:
        return f"signal {name} run on its own gave no answer either -- {exc}"
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu = (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)
    if cpu >= limit:
        return (f"signal {name} run on its own spent {cpu:.2f} s of CPU, at or over its {limit:g} s "
                f"timeout: a regression in the signal, not load (exit {result.returncode})")
    return (f"signal {name} run on its own spent {cpu:.2f} s of CPU against its {limit:g} s timeout: "
            f"starved, not a regression (exit {result.returncode})")


@dataclass(frozen=True)
class PolicyCase:
    name: str
    command: str
    should_allow: bool
    expected_text: str | None = None
    extra_tool_input: dict[str, object] | None = None
    extra_event: dict[str, object] | None = None
    include_timeout: bool = True
    tool_name: str = "Bash"
    # Environment for the engine and its signals, e.g. a signal's verdict override. Pairs, because
    # a frozen dataclass cannot default to a dict.
    extra_env: tuple[tuple[str, str], ...] = ()
    # Whether the fixture conversation ends on the user's `authorize commit`. `None`: only when the
    # command names a commit or a lint, so other guards' cases are not refused by the commit gate.
    commit_authorization: bool | None = None
    # Text that must not appear: cupcake lists every denial, so a case can assert another guard
    # stayed quiet.
    absent_text: str | None = None


DEFAULT_BASH_TIMEOUT_MS = 30000

# The commit and lint gates read the conversation: cases that need them open get a fixture
# transcript, and its spent authorizations go here, not to this checkout's `.cupcake/state`.
_COMMIT_AUTH_DIR = Path(tempfile.mkdtemp(prefix="cupcake-policy-regression-commit-auth-"))
atexit.register(shutil.rmtree, _COMMIT_AUTH_DIR, True)
COMMIT_AUTH_STATE = _COMMIT_AUTH_DIR / "commit-authorizations.jsonl"
COMMIT_AUTH_TRIGGERS = ("commit", "fmt", "clippy", "shellcheck", "ruff", "black", "prettier",
                        "eslint", "comment-caps", "lossy-utf8", "check.sh", "--fix")


def commit_auth_transcript(name: str, tool_name: str, tool_input: dict[str, object]) -> tuple[Path, str]:
    """A transcript whose last typed prompt is `authorize commit`, ending at this tool call."""
    tool_use_id = f"toolu_regression_{name}"
    prompt_uuid, call_uuid = f"{name}-prompt", f"{name}-call"
    entries = [
        {"type": "user", "uuid": prompt_uuid, "parentUuid": None, "isSidechain": False,
         "origin": {"kind": "human"}, "promptSource": "typed",
         "message": {"role": "user", "content": "authorize commit"}},
        {"type": "assistant", "uuid": call_uuid, "parentUuid": prompt_uuid, "isSidechain": False,
         "message": {"role": "assistant", "content": [
             {"type": "tool_use", "id": tool_use_id, "name": tool_name, "input": tool_input}]}},
    ]
    path = _COMMIT_AUTH_DIR / f"{name}.jsonl"
    path.write_text("".join(json.dumps(e) + "\n" for e in entries), encoding="utf-8")
    return path, tool_use_id

# `opa test` over the orphaned suites, measured 2026-08-31 at loadavg ~9: 0.113s at the slowest.
OPA_TEST_TIMEOUT_SECONDS = 10.0
# test-cupcake-delivered-shape.py is not run from here: check.sh runs it as its own stage.

# Assembled rather than written whole, so this file is not itself denied by the
# guard it tests when an agent edits it through a Bash command.
ROOT_DELETE = " ".join(["rm", "-rf", "/"])
PUSH_TO_MAIN = " ".join(["git", "push", "origin", "main"])
MANUAL_PGREP = " ".join(["pg" + "rep", "-x", "steam"])
# The focus-addressed key injector `block_compositor_input_injection` refuses, for the same reason.
FOCUS_PRESS_TOOL = "w" + "type"
UNTARGETED_PRESS_REASON = "This press names no target window"

# `git worktree list --porcelain`-shaped fixture for the worktree-target
# exception cases in the main-commit/main-push guards.
WORKTREE_FIXTURE = (
    "worktree /home/banon/projects/er-mods-rs\n"
    "HEAD 0000000000000000000000000000000000000000\n"
    "branch refs/heads/main\n"
    "\n"
    "worktree /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate\n"
    "HEAD 1111111111111111111111111111111111111111\n"
    "branch refs/heads/feature/portrait-stats-crate\n"
)

# Another repository with a worktree on a feature branch, its main checkout on main, and a plain
# directory, for `worktree_branches`, whose listing used to come from this checkout alone: on
# 2026-12-01 a commit into a non-main worktree of /home/banon/.config/cupcake was denied from an
# er-mods-rs session on main. Built with real git; the cases below leave the signal unpinned.
_OTHER_REPO_FIXTURE_DIR = Path(tempfile.mkdtemp(prefix="cupcake-policy-regression-other-repo-"))
atexit.register(shutil.rmtree, _OTHER_REPO_FIXTURE_DIR, True)
OTHER_REPO_MAIN = _OTHER_REPO_FIXTURE_DIR / "other-repo"
OTHER_REPO_WORKTREE = _OTHER_REPO_FIXTURE_DIR / "other-repo-feature-wt"
OTHER_REPO_WORKTREE_BRANCH = "feature/other-repo-work"
OTHER_REPO_PLAIN_DIR = _OTHER_REPO_FIXTURE_DIR / "plain-dir"

# Worktrees in the middle of a rebase, which porcelain prints as `detached` (2026-12-03, session
# 9853a628: a commit into .worktrees/pr-dllmain-steam-deadlock mid-rebase was denied from a session
# on main). One per rebase backend on a feature branch, one rebasing main (from a second repository,
# whose main checkout sits on another branch so main is free to rebase), and one detached with no
# rebase at all.
OTHER_REPO_REBASING_WT = _OTHER_REPO_FIXTURE_DIR / "other-repo-rebasing-wt"
OTHER_REPO_REBASING_BRANCH = "feature/other-repo-rebasing"
OTHER_REPO_APPLY_REBASING_WT = _OTHER_REPO_FIXTURE_DIR / "other-repo-apply-rebasing-wt"
OTHER_REPO_APPLY_REBASING_BRANCH = "feature/other-repo-apply-rebasing"
OTHER_REPO_DETACHED_WT = _OTHER_REPO_FIXTURE_DIR / "other-repo-detached-wt"
REBASE_MAIN_REPO = _OTHER_REPO_FIXTURE_DIR / "rebase-main-repo"
REBASE_MAIN_WT = _OTHER_REPO_FIXTURE_DIR / "rebase-main-wt"

_FIXTURE_IDENTITY = ("-c", "user.email=selftest@example.invalid", "-c", "user.name=selftest",
                     "-c", "commit.gpgsign=false")


def build_other_repo_fixture() -> None:
    """`OTHER_REPO_MAIN` on main, with `OTHER_REPO_WORKTREE` registered on a feature branch, and
    the rebasing and detached worktrees above."""
    if (REBASE_MAIN_WT / ".git").exists():
        return
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}

    def git(*args: str, check: bool = True) -> None:
        starved_or_hung.run(["git", *args], env=env, text=True, check=check, window=10)

    def stop_mid_rebase(wt: Path, *rebase_args: str) -> None:
        """Commit a change on `wt`'s branch, commit a conflicting one on a new upstream, and rebase
        `wt`'s branch onto it, which stops on the conflict with head detached."""
        w = str(wt)
        (wt / "f").write_text("ours\n", encoding="utf-8")
        git("-C", w, "add", "f")
        git("-C", w, *_FIXTURE_IDENTITY, "commit", "-q", "--no-verify", "-m", "ours")
        branch = starved_or_hung.run(["git", "-C", w, "branch", "--show-current"], env=env,
                                     text=True, check=True, window=10).stdout.strip()
        upstream = f"upstream-of-{branch.replace('/', '-')}"
        git("-C", w, "checkout", "-q", "-b", upstream, "HEAD~1")
        (wt / "f").write_text("upstream\n", encoding="utf-8")
        git("-C", w, "add", "f")
        git("-C", w, *_FIXTURE_IDENTITY, "commit", "-q", "--no-verify", "-m", "upstream")
        git("-C", w, "checkout", "-q", branch)
        git("-C", w, *_FIXTURE_IDENTITY, "rebase", *rebase_args, upstream, check=False)
        state = "rebase-apply" if "--apply" in rebase_args else "rebase-merge"
        gitdir = starved_or_hung.run(["git", "-C", w, "rev-parse", "--path-format=absolute",
                                      "--git-path", state], env=env, text=True,
                                     check=True, window=10).stdout.strip()
        if not Path(gitdir, "head-name").is_file():
            raise AssertionError(f"fixture {wt} did not stop mid-rebase ({gitdir} has no head-name)")

    OTHER_REPO_PLAIN_DIR.mkdir(parents=True, exist_ok=True)
    git("init", "-q", "-b", "main", str(OTHER_REPO_MAIN))
    m = str(OTHER_REPO_MAIN)
    git("-C", m, *_FIXTURE_IDENTITY, "commit", "-q", "--allow-empty", "--no-verify", "-m", "base")
    git("-C", m, "worktree", "add", "-q", "-b", OTHER_REPO_WORKTREE_BRANCH, str(OTHER_REPO_WORKTREE))
    git("-C", m, "worktree", "add", "-q", "--detach", str(OTHER_REPO_DETACHED_WT))
    for wt, branch, args in ((OTHER_REPO_REBASING_WT, OTHER_REPO_REBASING_BRANCH, ()),
                             (OTHER_REPO_APPLY_REBASING_WT, OTHER_REPO_APPLY_REBASING_BRANCH,
                              ("--apply",))):
        git("-C", m, "worktree", "add", "-q", "-b", branch, str(wt))
        stop_mid_rebase(wt, *args)

    r = str(REBASE_MAIN_REPO)
    git("init", "-q", "-b", "main", r)
    git("-C", r, *_FIXTURE_IDENTITY, "commit", "-q", "--allow-empty", "--no-verify", "-m", "base")
    git("-C", r, "checkout", "-q", "-b", "side")
    git("-C", r, "worktree", "add", "-q", str(REBASE_MAIN_WT), "main")
    stop_mid_rebase(REBASE_MAIN_WT)

# The `frida_evidence` fixtures: without them a verdict would read this machine's Frida log under
# `XDG_STATE_HOME`. Pinned through `ER_FRIDA_EVIDENCE_LOG`, the reader's own log path, rather than
# an override word that makes the signal print `PROVEN`, so the real reader still runs.
_FRIDA_FIXTURE_DIR = Path(tempfile.mkdtemp(prefix="cupcake-policy-regression-frida-"))
atexit.register(shutil.rmtree, _FRIDA_FIXTURE_DIR, True)

# Never created, so the reader prints `UNPROVEN no-frida-evidence` on every host.
FRIDA_EVIDENCE_ABSENT = _FRIDA_FIXTURE_DIR / "absent.jsonl"

# Dated far enough ahead that `head_commit_time` can never spend it.
FRIDA_EVIDENCE_PROVEN = _FRIDA_FIXTURE_DIR / "proven.jsonl"
FRIDA_EVIDENCE_PROVEN.write_text(
    json.dumps(
        {
            "at": 2**40,
            "kind": "telemetry",
            "crate": "er-policy-regression",
            "log": "/dev/null",
            "line": "[policy-regression] a measurement that is not this machine's",
        }
    )
    + "\n",
    encoding="utf-8",
)

# The `stamped_run` fixtures, pinned through `ER_ME3_RUN_ROOT` for the reason the Frida ones are:
# `scripts/cupcake_stamped_run.py` builds a real repository and run root, kept up by this
# process's pid. Per case, not global, because `scripts/cupcake_fix_claim.py` reads the same
# variable.
sys.path.insert(0, str(REPO_ROOT / "scripts"))
import cupcake_stamped_run  # noqa: E402

_STAMPED_RUN_DIR = Path(tempfile.mkdtemp(prefix="cupcake-policy-regression-stamped-"))
atexit.register(shutil.rmtree, _STAMPED_RUN_DIR, True)
STAMPED_FIXTURE = cupcake_stamped_run.build_fixture_repo(_STAMPED_RUN_DIR)
STAMPED_GAME_DIR = _STAMPED_RUN_DIR / "game"
STAMPED_GAME_DIR.mkdir()
# Never created, so the signal answers `UNPROVEN no-run` on every host.
STAMPED_RUNS_ABSENT = _STAMPED_RUN_DIR / "runs-absent"
# A live run whose log names the fixture branch's tip.
STAMPED_RUNS_PROVEN = _STAMPED_RUN_DIR / "runs-proven"
cupcake_stamped_run.write_run(
    STAMPED_RUNS_PROVEN, "br-20990101-000000-0001", pid=os.getpid(), stamp=STAMPED_FIXTURE["head"]
)
# A live run that stamped only the base, below the tip's crate change: up, on the branch, and
# nothing ran the tip.
STAMPED_RUNS_UNSTAMPED = _STAMPED_RUN_DIR / "runs-unstamped"
cupcake_stamped_run.write_run(
    STAMPED_RUNS_UNSTAMPED, "br-20990101-000000-0002", pid=os.getpid(), stamp=STAMPED_FIXTURE["base"]
)

# The `worktree_remove_dirty` fixtures: a real repository with a clean worktree, one holding an
# untracked file, one a modified file, one a target/ run output, and one whose target/ holds only a
# cargo build tree and check-suite scratch. The cases leave the signal unpinned, so the real
# `git status` runs.
import cupcake_worktree_remove_dirty  # noqa: E402

_WT_REMOVE_DIR = Path(tempfile.mkdtemp(prefix="cupcake-policy-regression-wt-remove-"))
atexit.register(shutil.rmtree, _WT_REMOVE_DIR, True)
WT_REMOVE_FIXTURE = cupcake_worktree_remove_dirty.build_fixture(_WT_REMOVE_DIR)


def stamped_run_env(runs: Path) -> tuple[tuple[str, str], ...]:
    """`extra_env` for a case about the stamped form, reading `runs` as the run root."""
    return (
        ("ER_ME3_RUN_ROOT", str(runs)),
        ("ER_GAME_DIR", str(STAMPED_GAME_DIR)),
        # The rulebook runs the signal from under this directory, and the caller's own value may
        # name a checkout that does not have the script.
        ("CLAUDE_PROJECT_DIR", str(REPO_ROOT)),
    )


STAMPED_RUN_EVENT = {"cwd": STAMPED_FIXTURE["repo"]}

# A project dir with no `.cupcake`, as in a session started in the home directory.
STAMPED_FOREIGN_PROJECT_DIR = _STAMPED_RUN_DIR / "project-dir-without-cupcake"
STAMPED_FOREIGN_PROJECT_DIR.mkdir()

# Transcripts for the `user_asked_teardown` signal, which reads the user's last typed message by
# walking back from the pending tool call's own transcript line. The default event names a
# transcript that does not exist, so every other case reads `NOTASKED`; a case about the request
# names one of these in `extra_event` along with the tool call id the transcript holds.
TEARDOWN_REQUEST_TOOL_USE_ID = "toolu_policy_regression_teardown"


def _teardown_request_transcript(name: str, prompt: str) -> str:
    path = _FRIDA_FIXTURE_DIR / f"{name}.jsonl"
    entries = [
        {"type": "user", "uuid": f"{name}-u", "parentUuid": None,
         "origin": {"kind": "human"}, "promptSource": "typed",
         "message": {"role": "user", "content": prompt}},
        {"type": "assistant", "uuid": f"{name}-a", "parentUuid": f"{name}-u",
         "message": {"role": "assistant", "content": [
             {"type": "tool_use", "id": TEARDOWN_REQUEST_TOOL_USE_ID, "name": "Bash",
              "input": {"command": "python3 scripts/er-teardown.py"}}]}},
    ]
    path.write_text("".join(json.dumps(e) + "\n" for e in entries), encoding="utf-8")
    return str(path)


# The prompt the guard refused to obey on 2026-10-16, verbatim.
TEARDOWN_ASKED_EVENT = {
    "transcript_path": _teardown_request_transcript(
        "teardown-asked", "do I need to keep the game up? If no, close it"
    ),
    "tool_use_id": TEARDOWN_REQUEST_TOOL_USE_ID,
}
TEARDOWN_NOT_ASKED_EVENT = {
    "transcript_path": _teardown_request_transcript(
        "teardown-not-asked", "Has that branch been merged already?"
    ),
    "tool_use_id": TEARDOWN_REQUEST_TOOL_USE_ID,
}


def _make_conflict_fixture(root: Path) -> tuple[Path, Path]:
    """A repo stopped in a merge with one crate source conflicted and one clean.

    Returns `(conflicted, clean)`, both absolute. The Frida gate admits an Edit to the first --
    resolving it combines changes that are each already committed -- and must still refuse the
    second, which sits in the same stopped merge but has nothing to resolve. Built for real rather
    than described, because the verdict comes from git (`ls-files --unmerged` and the git dir's
    `MERGE_HEAD`), not from anything in the event.
    """
    repo = root / "conflict-repo"
    conflicted = repo / "crates" / "demo" / "src" / "addr.rs"
    clean = repo / "crates" / "demo" / "src" / "lib.rs"
    conflicted.parent.mkdir(parents=True)

    def git(*argv: str, check: bool = True) -> None:
        starved_or_hung.run(
            [
                "git",
                "-c", "user.name=policy-regression",
                "-c", "user.email=policy-regression@invalid",
                "-c", "commit.gpgsign=false",
                "-c", "core.hooksPath=/dev/null",
                "-c", "init.defaultBranch=base",
                "-C", str(repo),
                *argv,
            ],
            check=check,
            window=10,
        )

    git("init", "-q")
    conflicted.write_text("pub const A: u32 = 0;\n", encoding="utf-8")
    clean.write_text("mod addr;\n", encoding="utf-8")
    git("add", "-A")
    git("commit", "-q", "-m", "base")
    git("checkout", "-q", "-b", "side")
    conflicted.write_text("pub const A: u32 = 1;\n", encoding="utf-8")
    git("commit", "-q", "-am", "side")
    git("checkout", "-q", "base")
    conflicted.write_text("pub const A: u32 = 2;\n", encoding="utf-8")
    git("commit", "-q", "-am", "base change")
    git("merge", "-q", "side", check=False)
    return conflicted, clean


# Under the gitignored `target/` rather than `/tmp`, because a `.rs` path in `/tmp` is refused by
# the scratch-script guard before the Frida gate is ever asked.
(REPO_ROOT / "target").mkdir(exist_ok=True)
_CONFLICT_FIXTURE_DIR = Path(
    tempfile.mkdtemp(prefix="cupcake-policy-regression-conflict-", dir=REPO_ROOT / "target")
)
atexit.register(shutil.rmtree, _CONFLICT_FIXTURE_DIR, True)
CONFLICTED_RUST, CLEAN_RUST_IN_CONFLICTED_REPO = _make_conflict_fixture(_CONFLICT_FIXTURE_DIR)

# A crate source for the comment-only cases (2026-12-05): a `//!` comment naming a script, and a
# string literal holding `//` that must stay code. Under `target/` for the reason above.
_COMMENT_FIXTURE_DIR = Path(
    tempfile.mkdtemp(prefix="cupcake-policy-regression-comment-", dir=REPO_ROOT / "target")
)
atexit.register(shutil.rmtree, _COMMENT_FIXTURE_DIR, True)
COMMENTED_RUST = _COMMENT_FIXTURE_DIR / "crates" / "er-policy-comment" / "src" / "lib.rs"
COMMENTED_RUST.parent.mkdir(parents=True)
COMMENTED_RUST.write_text(
    "//! Measured with `python3 scripts/scan-struct-field-access.py --disp 0x258`.\n"
    'pub const URL: &str = "http://x"; // trailing\n'
    "pub fn f() -> u32 { 1 }\n",
    encoding="utf-8",
)

# A crate source for the dead-code deletion cases. The unreferenced name is assembled here, never
# spelled, because the reader searches every tracked file for it and this file is one of them.
_DEAD_FIXTURE_DIR = Path(
    tempfile.mkdtemp(prefix="cupcake-policy-regression-dead-", dir=REPO_ROOT / "target")
)
atexit.register(shutil.rmtree, _DEAD_FIXTURE_DIR, True)
DEAD_RUST = _DEAD_FIXTURE_DIR / "crates" / "er-policy-dead" / "src" / "lib.rs"
DEAD_RUST.parent.mkdir(parents=True)
DEAD_NAME = "_".join(["NOBODY", "READS", "THIS", "POLICY", "FIXTURE"])
DEAD_ITEM = f"/// Unreferenced.\npub const {DEAD_NAME}: u32 = 0x10;\n"
DEAD_STATEMENT = "        assert_eq!(1 + 1, 2);\n"
# An import a deletion left partly unused: narrowing it to the name still used is admitted.
DEAD_IMPORT = "use std::{fmt, sync::atomic::Ordering};\n"
DEAD_IMPORT_NARROWED = "use std::sync::atomic::Ordering;\n"
DEAD_RUST.write_text(
    f"{DEAD_IMPORT}\n"
    f"{DEAD_ITEM}\n"
    "pub const READ: u32 = 2;\n"
    "\n"
    "pub fn reader() -> u32 {\n"
    "    READ\n"
    "}\n"
    "\n"
    "#[cfg(test)]\n"
    "mod tests {\n"
    "    #[test]\n"
    "    fn checks() {\n"
    "        assert_eq!(super::reader(), 2);\n"
    f"{DEAD_STATEMENT}"
    "    }\n"
    "}\n",
    encoding="utf-8",
)

# A tracked crate source's committed content: a Write of it is a revert to head, which the reader
# admits whatever the working copy holds; a Write of it plus a line is not.
REVERT_HEAD_CONTENT = subprocess.run(
    ["git", "-C", str(REPO_ROOT), "show", "HEAD:crates/er-title-flow/src/lib.rs"],
    capture_output=True,
    text=True,
    check=True,
    timeout=10,
).stdout

# The conflict in `crates/er-npc-summons/src/addr.rs` whose resolution an Edit was refused for on
# 2026-10-13. The Frida gate admits a resolution built only from the two sides' lines, decided from
# the edit alone, so these cases need no stopped operation on disk.
ADDR_RS_ONTO_SIDE = [
    "/// `EquipGameData::AddInventoryEquip(egd, u32* handle, u32 quantity, bool, bool) -> i32`, the",
    "/// grant the lab's food and heal restock used (1.17.1 `0x140246480`, unmoved). The build importer",
    "/// declares it for its own grants.",
    "#[cfg(windows)]",
    "pub(crate) const ADD_INVENTORY_EQUIP: u32 =",
    "    er_build_import_runtime::grant::ADD_INVENTORY_EQUIP_RVA as u32;",
]
ADDR_RS_GET_SPAWN_POS = [
    "/// `SummonBuddyManager::GetSpawnPos_(mgr, u32 npcParamId, FloatVector4* in, FloatVector4* out)`:",
    "/// the summon reveal's ground snap, a sphere cast down through the point that leaves `out` equal",
    "/// to `in` on a miss (1.17.1 `0x1404bc950`, `IDENTICAL-WHOLE`).",
    "pub(crate) const GET_SPAWN_POS: u32 = 0x004b_c430;",
]
ADDR_RS_COMMIT_SIDE = [
    "/// `EquipGameData::AddInventoryEquip(egd, u32* handle, u32 quantity, bool, bool) -> i32`, the",
    "/// grant the lab's food and heal restock used (1.17.1 `0x140246480`, unmoved).",
    "pub(crate) const ADD_INVENTORY_EQUIP: u32 = 0x0024_6480;",
    *ADDR_RS_GET_SPAWN_POS,
    "",
    "/// `CSWorldGeomMan*` global (1.17.1 `0x143d6dc18`), carried by the data map, whose row for it",
    "/// (`WORLD_SINGLETON_B_RVA`, 389/394 votes) another crate declares.",
    "pub(crate) const CS_WORLD_GEOM_MAN_GLOBAL_RVA: usize = 0x3d6_9ba8;",
]
ADDR_RS_CONFLICT = "\n".join(
    [
        "<<<<<<< HEAD",
        *ADDR_RS_ONTO_SIDE,
        "=======",
        *ADDR_RS_COMMIT_SIDE,
        ">>>>>>> 4d0d7801 (fix(er-npc-summons): build ledge-side companions on ground, log their reveal)",
    ]
)
ADDR_RS_RESOLUTION = "\n".join([*ADDR_RS_ONTO_SIDE, *ADDR_RS_GET_SPAWN_POS])
ADDR_RS = REPO_ROOT / "crates" / "er-npc-summons" / "src" / "addr.rs"

# A read-only listing denied on native Linux on 2026-09-26, verbatim, by the pgrep guard and by
# the build-grep guard (`cargo|rustc` is only pgrep's pattern).
REPORTED_PROCESS_LISTING = (
    "pgrep -a -f 'cargo|rustc' | grep -v pgrep | cut -c1-200 | head; "
    'echo "--- agents:"; pgrep -a -x claude | cut -c1-120; '
    "pgrep -a -f '(^| |/)pi( |$)' | cut -c1-120 | head; "
    'echo "--- scan:"; cat /tmp/.../tasks/bv7bzk2t8.output'
)


def run_case(case: PolicyCase) -> None:
    tool_input: dict[str, object] = {"command": case.command}
    if case.include_timeout:
        tool_input["timeout"] = DEFAULT_BASH_TIMEOUT_MS
    if case.extra_tool_input:
        tool_input.update(case.extra_tool_input)
    event = harness.bash_event(case.command, session=f"cupcake-policy-regression-{case.name}",
                               branch="feature/policy-regression", tool_name=case.tool_name,
                               tool_input=tool_input)
    authorize = case.commit_authorization
    if authorize is None:
        authorize = any(word in case.command for word in COMMIT_AUTH_TRIGGERS)
    if authorize:
        path, tool_use_id = commit_auth_transcript(case.name, case.tool_name, tool_input)
        event["transcript_path"] = str(path)
        event["tool_use_id"] = tool_use_id
    if case.extra_event:
        event.update(case.extra_event)
    env = {**os.environ}
    env["CUPCAKE_COMMIT_AUTHORIZATION_STATE"] = str(COMMIT_AUTH_STATE)
    # CI checks out detached commits, so default to a feature branch unless the case sets or
    # removes the current_branch signal.
    signals = event.get("signals")
    if isinstance(signals, dict) and "current_branch" in signals:
        branch_signal = signals["current_branch"]
        if isinstance(branch_signal, dict):
            env["CUPCAKE_CURRENT_BRANCH_OVERRIDE"] = str(branch_signal.get("output", ""))
        else:
            env["CUPCAKE_CURRENT_BRANCH_OVERRIDE"] = str(branch_signal)
    elif isinstance(signals, dict):
        env["CUPCAKE_CURRENT_BRANCH_OVERRIDE"] = ""
    else:
        env["CUPCAKE_CURRENT_BRANCH_OVERRIDE"] = "feature/policy-regression"
    # Likewise worktree_branches: empty unless the case pins it.
    if isinstance(signals, dict) and "worktree_branches" in signals:
        wt_signal = signals["worktree_branches"]
        if isinstance(wt_signal, dict):
            env["CUPCAKE_WORKTREE_BRANCHES_OVERRIDE"] = str(wt_signal.get("output", ""))
        else:
            env["CUPCAKE_WORKTREE_BRANCHES_OVERRIDE"] = str(wt_signal)
    else:
        env["CUPCAKE_WORKTREE_BRANCHES_OVERRIDE"] = ""

    if isinstance(signals, dict) and "origin_main_oids" in signals:
        oid_signal = signals["origin_main_oids"]
        env["CUPCAKE_ORIGIN_MAIN_OIDS_OVERRIDE"] = str(oid_signal.get("output", "") if isinstance(oid_signal, dict) else oid_signal)
    else:
        env["CUPCAKE_ORIGIN_MAIN_OIDS_OVERRIDE"] = "a" * 40 + " " + "a" * 40

    # The runtime-evidence verdict, so push cases do not read this checkout's real launches.
    # `NOTRUNTIME` (a push touching no crate) never denies and asserts no run; cases about the
    # guard override it through `extra_env`.
    env["CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE"] = "NOTRUNTIME"

    # The Frida verdict, absent by default: that can only withhold an exception, never mask a
    # deny. `extra_env` below wins.
    env["ER_FRIDA_EVIDENCE_LOG"] = str(FRIDA_EVIDENCE_ABSENT)

    # The pgrep guard stands down on native Linux, and the pgrep deny cases are about WSL.
    env["CUPCAKE_HOST_PLATFORM_OVERRIDE"] = "wsl"

    # The elden_ring_game_live signal behind `git_no_push_while_game_live` reads whether this
    # machine has a game up, so every push-shaped case would turn on what the user is playing.
    # No game by default, the direction that never denies; the cases about this guard pin a status
    # line and a launch record through `extra_env`.
    env["ELDEN_RING_GAME_LIVE_OVERRIDE"] = ""
    env["ELDEN_RING_AGENT_RUN_OVERRIDE"] = ""

    # The main_sync_state signal behind `no_work_on_stale_main` asks origin whether this
    # checkout's local `main` is behind, so every Edit, Write and Agent case would turn on what
    # was merged on GitHub lately. In sync by default; the guard's cases pin `behind` or
    # `diverged` through `extra_env`, and the signal still classifies the tool call itself.
    env["CUPCAKE_MAIN_SYNC_OVERRIDE"] = ""

    env.update(dict(case.extra_env))
    env["ER_OPA_BUILD_CACHE"] = str(_OPA_BUILD_CACHE_DIR)
    if _REAL_OPA:
        env["ER_OPA_REAL"] = _REAL_OPA

    # The debug trace holds every signal's value, which is where an `unchecked` that ran out of
    # time shows (CaseNoVerdict). A fresh directory per attempt, so a retry reads its own trace.
    debug_dir = Path(tempfile.mkdtemp(prefix=re.sub(r"[^\w.-]", "_", case.name[:60]) + "-", dir=_DEBUG_ROOT))
    try:
        result = starved_or_hung.run(
            cupcake_eval_argv() + ["--debug-files", "--debug-dir", str(debug_dir)],
            cwd=REPO_ROOT,
            input=json.dumps(event),
            text=True,
            env=env,
            window=CASE_TIMEOUT_SECONDS,
            note=lambda line: print(f"{case.name}: {line}", file=sys.stderr, flush=True),
        )
    except starved_or_hung.NoAnswer as exc:
        shutil.rmtree(debug_dir, ignore_errors=True)
        raise CaseTimedOut(str(exc)) from exc
    output = result.stdout + result.stderr
    allowed = result.returncode == 0
    problem = None
    if allowed != case.should_allow:
        problem = f"{case.name}: expected allow={case.should_allow}, got returncode={result.returncode}\n{output}"
    elif case.expected_text and case.expected_text not in output:
        problem = f"{case.name}: missing {case.expected_text!r}\n{output}"
    elif case.absent_text and case.absent_text in output:
        problem = f"{case.name}: unexpected {case.absent_text!r}\n{output}"
    # Only a wrong answer is looked into: a right one reached without a signal is what it was
    # before this check existed.
    missing = no_verdict_reading(output, debug_dir) if problem else None
    shutil.rmtree(debug_dir, ignore_errors=True)
    if missing:
        reading, dropped = missing
        raise CaseNoVerdict(f"no verdict: {reading}", dropped, event, env)
    if problem:
        raise AssertionError(problem)


# Rego unit suites that scripts/check.sh's per-suite `opa test` list does not run. A new suite
# belongs here unless it is added to that list.
ORPHANED_REGO_SUITES = [
    [
        ".cupcake/system/commands.rego",
        ".cupcake/policies/claude/builtins/protected_paths.rego",
        ".cupcake/tests/protected_paths_test.rego",
    ],
    [
        ".cupcake/system/commands.rego",
        ".cupcake/policies/claude/guard_layer_destructive_guard.rego",
        ".cupcake/tests/guard_layer_destructive_guard_test.rego",
    ],
    [
        ".cupcake/system/commands.rego",
        ".cupcake/policies/claude/edit_no_tmp_scripts_guard.rego",
        ".cupcake/tests/edit_no_tmp_scripts_guard_test.rego",
    ],
    [
        ".cupcake/system/commands.rego",
        ".cupcake/policies/claude/monitor_rate_limit.rego",
        ".cupcake/tests/monitor_rate_limit_test.rego",
    ],
    [
        ".cupcake/system/commands.rego",
        ".cupcake/policies/claude/no_subagent_monitor.rego",
        ".cupcake/tests/no_subagent_monitor_test.rego",
    ],
    [
        # The policy uses commands.rego's decomposition; a suite compiles only the files named.
        ".cupcake/system/commands.rego",
        ".cupcake/policies/claude/teardown_must_relaunch.rego",
        ".cupcake/tests/teardown_must_relaunch_test.rego",
    ],
    [
        ".cupcake/policies/claude/no_source_edit_during_live_run.rego",
        ".cupcake/tests/no_source_edit_during_live_run_test.rego",
    ],
    [
        ".cupcake/policies/claude/no_unbacked_claim.rego",
        ".cupcake/tests/no_unbacked_claim_test.rego",
    ],
    [
        ".cupcake/policies/claude/no_repo_network_banners_prompt_context.rego",
        ".cupcake/tests/no_repo_network_banners_prompt_context_test.rego",
    ],
]


# The two signals behind `ER-EFFECTS-REQUIRE-RUNTIME-EVIDENCE`, run directly, for two faults a
# policy test cannot see: a signal that exits non-zero reaches the policy as an `{"error": ...}`
# object instead of its word, and the verdict must be about the repository the command pushes
# (`cd <worktree> && git push`). The target cannot exist, so no case reads this machine's runs.
RUNTIME_EVIDENCE_SIGNALS = (
    ".cupcake/signals/runtime_evidence_for_head.sh",
    ".cupcake/signals/runtime_evidence_note.sh",
)

SIGNAL_TIMEOUT_SECONDS = 25.0


def _signal_event(command: str) -> str:
    return json.dumps(
        {
            "session_id": "cupcake-signal-contract",
            "transcript_path": "/tmp/cupcake-signal-contract.jsonl",
            "cwd": str(REPO_ROOT),
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": command, "timeout": DEFAULT_BASH_TIMEOUT_MS},
        }
    )


def _run_signal(script: str, command: str) -> subprocess.CompletedProcess[str]:
    return starved_or_hung.run(
        ["bash", str(REPO_ROOT / script)],
        cwd=REPO_ROOT,
        input=_signal_event(command),
        text=True,
        window=SIGNAL_TIMEOUT_SECONDS,
    )


def run_runtime_evidence_signal_checks() -> None:
    absent = "/nonexistent-checkout-cupcake-signal-contract"
    for script in RUNTIME_EVIDENCE_SIGNALS:
        for command in ("cargo fmt --check", f"cd {absent} && git push -u origin HEAD"):
            result = _run_signal(script, command)
            if result.returncode != 0:
                raise AssertionError(
                    f"{script} exited {result.returncode} on {command!r}. A signal that exits "
                    "non-zero is replaced by a failure record, and every word the policy "
                    f"compares against goes undefined.\n{result.stdout}\n{result.stderr}"
                )

    verdict = _run_signal(RUNTIME_EVIDENCE_SIGNALS[0], f"cd {absent} && git push -u origin HEAD")
    if verdict.stdout.strip() != "UNKNOWN":
        raise AssertionError(
            "a push redirected at a directory that is not a working tree of this repository must "
            f"answer UNKNOWN, not a verdict about the caller's own checkout; got "
            f"{verdict.stdout.strip()!r}"
        )

    run_runtime_evidence_long_input_checks()


# Long inputs break `printf ... | grep -q`: grep exits at its first match, printf hits a closed
# pipe, and under `pipefail` that becomes the status (measured 2026-10-13: 8000 crate paths read
# as `NOTRUNTIME`). Each signal runs with SIGPIPE default and ignored, as cupcake can leave it.
LONG_INPUT_LINES = 8000
NOT_RUNTIME_ANSWERS = {
    ".cupcake/signals/runtime_evidence_for_head.sh": "NOTRUNTIME",
    ".cupcake/signals/runtime_evidence_note.sh": "no crate under crates/ changed since origin/main",
}


def _long_crate_diff_repo(root: Path) -> Path:
    """A throwaway repository whose tip names LONG_INPUT_LINES files under crates/.

    Built with plumbing, one blob under every path, so it writes no files to disk. It has no
    `origin/main`, so the signals read the tip's own `git show --name-only`.
    """
    repo = root / "long-diff"
    repo.mkdir()

    def git(*args: str, stdin: str | None = None) -> str:
        return starved_or_hung.run(
            ["git", *args],
            cwd=repo,
            input=stdin,
            text=True,
            check=True,
            window=SIGNAL_TIMEOUT_SECONDS,
        ).stdout.strip()

    git("init", "-q", "-b", "base", ".")
    git("config", "user.email", "selftest@example.invalid")
    git("config", "user.name", "selftest")
    git("config", "commit.gpgsign", "false")
    blob = git("hash-object", "-w", "--stdin", stdin="seed\n")
    git("update-index", "--add", "--cacheinfo", f"100644,{blob},seed")
    base = git("commit-tree", "-m", "the base", git("write-tree"))
    git(
        "update-index",
        "--index-info",
        stdin="".join(
            f"100644 blob {blob}\tcrates/er-many/src/file-{i:05d}.rs\n"
            for i in range(1, LONG_INPUT_LINES + 1)
        ),
    )
    tip = git("commit-tree", "-p", base, "-m", "many crate paths", git("write-tree"))
    git("update-ref", "HEAD", tip)
    return repo


def _run_signal_with(
    script: str, event: str, cwd: Path, env: dict[str, str], ignore_sigpipe: bool
) -> subprocess.CompletedProcess[str]:
    argv = ["bash", str(REPO_ROOT / script)]
    if ignore_sigpipe:
        # `exec` keeps an ignored disposition, and bash cannot un-ignore a signal it starts with.
        argv = ["bash", "-c", "trap '' PIPE; exec bash \"$0\"", str(REPO_ROOT / script)]
    return starved_or_hung.run(
        argv,
        cwd=cwd,
        input=event,
        text=True,
        window=SIGNAL_TIMEOUT_SECONDS,
        env=env,
    )


def run_runtime_evidence_long_input_checks() -> None:
    absent = "/nonexistent-checkout-cupcake-signal-contract"
    with tempfile.TemporaryDirectory(prefix="cupcake-long-input-") as tmp:
        root = Path(tmp)
        repo = _long_crate_diff_repo(root)
        # One run whose log has no build line, and an empty game dir: measurable, never the tip.
        (root / "runs" / "br-nobuild").mkdir(parents=True)
        (root / "runs" / "br-nobuild" / "er-thing.log").write_text("some other log\n")
        (root / "nogame").mkdir()
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith("GIT_") and not k.startswith("CUPCAKE_RUNTIME_EVIDENCE")
        }
        env["ER_ME3_RUN_ROOT"] = str(root / "runs")
        env["ER_GAME_DIR"] = str(root / "nogame")

        # The padding is its own JSON lines after the command, so `grep` meets `push` long before
        # the end of its input. One long line would not do it: grep reads a whole line first.
        padded_push = json.dumps(
            {
                **json.loads(_signal_event(f"cd {absent} && git push -u origin HEAD")),
                "padding": ["x" * 40] * LONG_INPUT_LINES,
            },
            indent=1,
        )
        for ignore_sigpipe in (False, True):
            mode = "SIGPIPE ignored" if ignore_sigpipe else "SIGPIPE default"
            for script, not_runtime in NOT_RUNTIME_ANSWERS.items():
                result = _run_signal_with(
                    script, _signal_event("cargo fmt --check"), repo, env, ignore_sigpipe
                )
                answer = result.stdout.strip()
                if result.returncode != 0 or answer == not_runtime or "Broken pipe" in result.stderr:
                    raise AssertionError(
                        f"{script} ({mode}) on a tip naming {LONG_INPUT_LINES} paths under crates/ "
                        f"exited {result.returncode} and answered {answer!r}; it must exit 0, must "
                        f"not answer {not_runtime!r}, and must not report a broken pipe.\n"
                        f"{result.stderr}"
                    )
            push = _run_signal_with(
                RUNTIME_EVIDENCE_SIGNALS[0], padded_push, REPO_ROOT, env, ignore_sigpipe
            )
            if push.stdout.strip() != "UNKNOWN" or "Broken pipe" in push.stderr:
                raise AssertionError(
                    f"{RUNTIME_EVIDENCE_SIGNALS[0]} ({mode}) on a padded push redirected at "
                    f"{absent} answered {push.stdout.strip()!r}; it must answer UNKNOWN without "
                    f"reporting a broken pipe.\n{push.stderr}"
                )


HOST_PLATFORM_SIGNAL = ".cupcake/signals/host_platform.sh"
HOST_PLATFORM_ANSWERS = {"wsl", "native", "unknown"}


def run_host_platform_signal_checks() -> None:
    """The host_platform signal must answer one known word, and never `native` on a WSL kernel.

    `block_manual_pgrep` stands down only on `native`. Every other answer keeps the guard, so the
    dangerous failure is the one direction this checks: a WSL host reported as native, which would
    switch the WSL false-negative guard off exactly where it is needed. The cases in `main()` pin
    the answer through the override, so they cannot see what the script does unpinned; this does.
    """
    env = {k: v for k, v in os.environ.items() if k != "CUPCAKE_HOST_PLATFORM_OVERRIDE"}
    result = starved_or_hung.run(
        [str(REPO_ROOT / HOST_PLATFORM_SIGNAL)],
        cwd=REPO_ROOT,
        input=_signal_event("true"),
        text=True,
        window=SIGNAL_TIMEOUT_SECONDS,
        env=env,
    )
    answer = result.stdout.strip()
    if result.returncode != 0 or answer not in HOST_PLATFORM_ANSWERS:
        raise AssertionError(
            f"{HOST_PLATFORM_SIGNAL} exited {result.returncode} with {answer!r}; it must exit 0 "
            f"with one of {sorted(HOST_PLATFORM_ANSWERS)}.\n{result.stderr}"
        )
    osrelease = Path("/proc/sys/kernel/osrelease")
    if osrelease.is_file() and "microsoft" in osrelease.read_text(errors="replace").lower():
        if answer != "wsl":
            raise AssertionError(
                f"{HOST_PLATFORM_SIGNAL} answered {answer!r} on a WSL kernel "
                f"({osrelease.read_text(errors='replace').strip()!r}); it must answer 'wsl', or the "
                "pgrep guard stands down on the one kind of host it exists for."
            )
    for pinned in ("wsl", "native"):
        pinned_result = starved_or_hung.run(
            [str(REPO_ROOT / HOST_PLATFORM_SIGNAL)],
            cwd=REPO_ROOT,
            text=True,
            window=SIGNAL_TIMEOUT_SECONDS,
            env={**env, "CUPCAKE_HOST_PLATFORM_OVERRIDE": pinned},
        )
        if pinned_result.stdout.strip() != pinned:
            raise AssertionError(
                f"{HOST_PLATFORM_SIGNAL} ignored CUPCAKE_HOST_PLATFORM_OVERRIDE={pinned!r} "
                f"(answered {pinned_result.stdout.strip()!r}); the regression cases depend on it."
            )


WORKTREE_BRANCHES_SIGNAL = ".cupcake/signals/worktree_branches.sh"


def run_worktree_branches_signal_checks() -> None:
    """`worktree_branches` lists another repository's worktrees for a `git -C` target into it.

    Run directly, unpinned, from this checkout: its own listing must still come first, a target in
    another repository must add that repository's blocks (through a `bash -c` payload too), a plain
    directory must add nothing, and the override must replace the whole answer.
    """
    build_other_repo_fixture()
    env = {k: v for k, v in os.environ.items()
           if k != "CUPCAKE_WORKTREE_BRANCHES_OVERRIDE" and not k.startswith("GIT_")}
    # The signal's 2.5 s reader timeout falls back to this checkout's listing alone, which a loaded
    # pre-push hit once and reported as a missing block; these checks test the reader, not its speed.
    env["CUPCAKE_WORKTREE_BRANCHES_TIMEOUT"] = "20"

    def signal(command: str, extra: dict[str, str] | None = None) -> str:
        result = starved_or_hung.run(
            ["bash", str(REPO_ROOT / WORKTREE_BRANCHES_SIGNAL)], cwd=REPO_ROOT,
            input=_signal_event(command), text=True,
            window=SIGNAL_TIMEOUT_SECONDS, env={**env, **(extra or {})},
        )
        if result.returncode != 0:
            raise AssertionError(
                f"{WORKTREE_BRANCHES_SIGNAL} exited {result.returncode} on {command!r}; a signal "
                f"that exits non-zero reaches both guards as a failure record.\n{result.stderr}"
            )
        return result.stdout

    own_first = f"worktree {REPO_ROOT}"
    wt_block = (f"worktree {OTHER_REPO_WORKTREE}\n", f"branch refs/heads/{OTHER_REPO_WORKTREE_BRANCH}")
    main_line = f"worktree {OTHER_REPO_MAIN}\n"
    for command in (
        f"git -C {OTHER_REPO_WORKTREE} commit -m ok",
        f"git -C '{OTHER_REPO_WORKTREE}/' status",
        f"bash -c 'git -C \"{OTHER_REPO_WORKTREE}\" commit -m ok'",
    ):
        out = signal(command)
        lines = out.splitlines()
        other_first = main_line.rstrip("\n")
        if (own_first not in lines or other_first not in lines
                or lines.index(own_first) > lines.index(other_first)):
            raise AssertionError(
                f"{WORKTREE_BRANCHES_SIGNAL} on {command!r} must print this checkout's listing "
                f"({own_first}) before the other repository's.\n{out[:600]}"
            )
        start = out.find(wt_block[0])
        if start < 0 or wt_block[1] not in out[start:].split("\n\n", 1)[0] or main_line not in out:
            raise AssertionError(
                f"{WORKTREE_BRANCHES_SIGNAL} on {command!r} did not list the other repository's "
                f"worktrees ({OTHER_REPO_WORKTREE} on {OTHER_REPO_WORKTREE_BRANCH}).\n{out[-1500:]}"
            )
        paths = [line for line in lines if line.startswith("worktree ")]
        if len(paths) != len(set(paths)):
            raise AssertionError(f"{WORKTREE_BRANCHES_SIGNAL} printed a worktree twice on {command!r}")
    for command in (f"git -C {OTHER_REPO_PLAIN_DIR} commit -m bad", "git -C relative/path commit -m x",
                    'git -C "$repo" commit -m x', "cargo fmt --check"):
        out = signal(command)
        if str(_OTHER_REPO_FIXTURE_DIR) in out:
            raise AssertionError(
                f"{WORKTREE_BRANCHES_SIGNAL} on {command!r} listed fixture paths it was not asked "
                f"about:\n{out[-800:]}"
            )
    # A worktree mid-rebase gets a `rebasing` line naming the branch it rebases; a detached one with
    # no rebase, and one on a branch, get none (2026-12-03).
    for target, want in ((OTHER_REPO_REBASING_WT, f"rebasing refs/heads/{OTHER_REPO_REBASING_BRANCH}"),
                         (OTHER_REPO_APPLY_REBASING_WT,
                          f"rebasing refs/heads/{OTHER_REPO_APPLY_REBASING_BRANCH}"),
                         (REBASE_MAIN_WT, "rebasing refs/heads/main"),
                         (OTHER_REPO_DETACHED_WT, None),
                         (OTHER_REPO_WORKTREE, None)):
        out = signal(f"git -C {target} commit -m x")
        start = out.find(f"worktree {target}\n")
        block = out[start:].split("\n\n", 1)[0].splitlines() if start >= 0 else []
        rebasing = [line for line in block if line.startswith("rebasing ")]
        if start < 0 or rebasing != ([want] if want else []):
            raise AssertionError(
                f"{WORKTREE_BRANCHES_SIGNAL} on a commit into {target} printed the block {block!r}; "
                f"its `rebasing` lines must be {[want] if want else []!r}.\n{out[-1200:]}"
            )
    pinned = signal(f"git -C {OTHER_REPO_WORKTREE} commit -m ok",
                    {"CUPCAKE_WORKTREE_BRANCHES_OVERRIDE": "worktree /pinned\nbranch refs/heads/x"})
    if pinned != "worktree /pinned\nbranch refs/heads/x":
        raise AssertionError(
            f"{WORKTREE_BRANCHES_SIGNAL} ignored CUPCAKE_WORKTREE_BRANCHES_OVERRIDE (answered "
            f"{pinned[:200]!r}); the regression cases depend on it."
        )


CURRENT_BRANCH_SIGNAL = ".cupcake/signals/current_branch.sh"


def run_current_branch_signal_checks() -> None:
    """`current_branch` names the branch being rebased while its checkout is mid-rebase.

    Run unpinned from each fixture worktree: a branch checked out prints itself, a rebase prints the
    branch it rebases (merge and apply backends, main included, so the guards still deny that), a
    detached head with no rebase prints nothing, and the override replaces the answer (2026-12-03,
    session 9853a628).
    """
    build_other_repo_fixture()
    env = {k: v for k, v in os.environ.items()
           if k != "CUPCAKE_CURRENT_BRANCH_OVERRIDE" and not k.startswith("GIT_")}

    def signal(cwd: Path, extra: dict[str, str] | None = None) -> str:
        result = starved_or_hung.run(
            ["bash", str(REPO_ROOT / CURRENT_BRANCH_SIGNAL)], cwd=cwd, input=_signal_event("git commit -m x"),
            text=True, window=SIGNAL_TIMEOUT_SECONDS,
            env={**env, **(extra or {})},
        )
        if result.returncode != 0:
            raise AssertionError(
                f"{CURRENT_BRANCH_SIGNAL} exited {result.returncode} in {cwd}; a signal that exits "
                f"non-zero reaches both guards as a failure record.\n{result.stderr}"
            )
        return result.stdout

    for cwd, want in ((OTHER_REPO_MAIN, "main"),
                      (OTHER_REPO_WORKTREE, OTHER_REPO_WORKTREE_BRANCH),
                      (OTHER_REPO_REBASING_WT, OTHER_REPO_REBASING_BRANCH),
                      (OTHER_REPO_APPLY_REBASING_WT, OTHER_REPO_APPLY_REBASING_BRANCH),
                      (REBASE_MAIN_WT, "main"),
                      (OTHER_REPO_DETACHED_WT, ""),
                      (OTHER_REPO_PLAIN_DIR, "")):
        got = signal(cwd)
        if got != want:
            raise AssertionError(f"{CURRENT_BRANCH_SIGNAL} in {cwd} answered {got!r}, not {want!r}.")
    pinned = signal(OTHER_REPO_REBASING_WT, {"CUPCAKE_CURRENT_BRANCH_OVERRIDE": "main"})
    if pinned != "main":
        raise AssertionError(
            f"{CURRENT_BRANCH_SIGNAL} ignored CUPCAKE_CURRENT_BRANCH_OVERRIDE (answered {pinned!r}); "
            "the regression cases depend on it."
        )


def run_signal_executable_checks() -> None:
    """Every script in `.cupcake/signals/` must be executable, with a shebang.

    A signal placed in that directory is auto-discovered and run as the command
    `./.cupcake/signals/<name>.sh` -- directly, not through `bash`. Without the executable bit the
    kernel refuses the exec and cupcake records exit code 126, and a signal that exits non-zero is
    not delivered to the policy as its output at all: the string is replaced by a failure record,
    `{"error", "exit_code", "output", "success"}`. Every string comparison the policy makes against
    a word is then undefined, the rule body fails, and the decision set comes back empty. Cupcake
    reports a clean allow and exits 0.

    So one missing `chmod +x` turns a guard off in production while `opa test` stays green, and
    nothing anywhere says so. Measured 2026-09-16 on `frida_evidence.sh`, which shipped without the
    bit: `cupcake eval` allowed a `crates/**/*.rs` edit carrying no measurement at all, which is the
    single thing that policy exists to refuse.

    Fixing the one file does not close the class. This does.
    """
    signals = sorted((REPO_ROOT / ".cupcake" / "signals").glob("*.sh"))
    if not signals:
        raise AssertionError(
            ".cupcake/signals/ holds no *.sh at all. Either the directory moved or this gate is "
            "watching the wrong place; an empty walk makes every signal innocent."
        )
    for script in signals:
        rel = script.relative_to(REPO_ROOT)
        if not os.access(script, os.X_OK):
            raise AssertionError(
                f"{rel} is not executable. Cupcake auto-discovers it and execs it directly, so "
                "the kernel refuses with exit code 126, cupcake replaces its output with a "
                "failure record, and every policy reading it silently allows. Run "
                f"`chmod +x {rel}`."
            )
        first = script.read_text(encoding="utf-8", errors="replace").splitlines()[:1]
        if not first or not first[0].startswith("#!"):
            raise AssertionError(
                f"{rel} has no shebang. Exec'd directly, it is the interpreter line that decides "
                "what runs it; without one the exec fails the same way a missing bit does."
            )


def run_rulebook_signal_path_checks() -> None:
    """Every rulebook signal that runs a `.cupcake/signals/` script finds it from a foreign project dir.

    A Claude session started in the home directory hands the hook `CLAUDE_PROJECT_DIR=/home/banon`.
    The global wrapper then passes no `--policy-dir`, cupcake reads this rulebook from the cwd, and
    an entry spelled `${CLAUDE_PROJECT_DIR:-...}/.cupcake/signals/<name>.sh` names a script that is
    not there: exit 127, no output, and the policy reading it falls back to its failure direction.
    Measured 2026-10-28: `er-teardown.py --reason=stamped-a5a9a5f8` and `--reason=push-a5a9a5f8`
    were denied with no signal answer, after run br-20261028-180526-7e85 had stamped a5a9a5f8.

    Each such command is run through `sh -c` with a `bash` on `PATH` that only prints the script path
    it was handed, so the check reads where the entry resolves without running the signal.
    """
    import yaml  # noqa: PLC0415 -- only this check reads the rulebook as YAML

    rulebook = yaml.safe_load((REPO_ROOT / ".cupcake" / "rulebook.yml").read_text(encoding="utf-8"))
    entries = {
        name: spec["command"]
        for name, spec in (rulebook.get("signals") or {}).items()
        if isinstance(spec, dict) and ".cupcake/signals/" in str(spec.get("command", ""))
    }
    if not entries:
        raise AssertionError(
            ".cupcake/rulebook.yml registers no `.cupcake/signals/` command. Either the entries "
            "moved or this check is reading the wrong file; an empty walk proves nothing."
        )
    with tempfile.TemporaryDirectory(prefix="cupcake-signal-path-") as raw:
        tmp = Path(raw)
        shim_dir = tmp / "bin"
        shim_dir.mkdir()
        shim = shim_dir / "bash"
        shim.write_text('#!/bin/sh\nprintf "%s" "$1"\n', encoding="utf-8")
        shim.chmod(0o755)
        foreign = tmp / "project-dir-without-cupcake"
        foreign.mkdir()
        for project_dir in (str(foreign), "", str(REPO_ROOT)):
            env = {**os.environ, "PATH": f"{shim_dir}{os.pathsep}{os.environ.get('PATH', '')}",
                   "CLAUDE_PROJECT_DIR": project_dir}
            for name, command in entries.items():
                want = str(REPO_ROOT / ".cupcake" / "signals" / f"{name}.sh")
                got = starved_or_hung.run(
                    ["sh", "-c", command], cwd=REPO_ROOT, env=env, input="", text=True, window=10,
                ).stdout
                if got != want:
                    raise AssertionError(
                        f"rulebook signal `{name}` with CLAUDE_PROJECT_DIR={project_dir!r} runs "
                        f"{got!r}, not {want!r}. A path that does not exist exits 127 with no "
                        "output, and the policy reading it acts as if the signal never answered."
                    )


def run_orphaned_rego_suites() -> None:
    if not shutil.which("opa"):
        print("skip: orphaned rego suites (no opa on PATH)")
        return
    for suite in ORPHANED_REGO_SUITES:
        result = starved_or_hung.run(
            # `--timeout 60s` replaces opa's 5 s per-test deadline, as check.sh's own sweep does:
            # under the load of a pre-push suite running beside others, seven
            # teardown_must_relaunch cases hit 5.5-6.5 s and failed with
            # eval_cancel_error while every one of them passes unloaded.
            ["opa", "test", "--timeout", "60s", *(str(REPO_ROOT / part) for part in suite)],
            cwd=REPO_ROOT,
            text=True,
            window=OPA_TEST_TIMEOUT_SECONDS,
        )
        if result.returncode != 0:
            raise AssertionError(
                f"opa test failed for {suite[-1]}:\n{result.stdout}\n{result.stderr}"
            )


# ~237 CPU-seconds of `cupcake eval` spawns (one event per process; no batch mode): 20.4s to 35.0s
# wall in three same-day runs, so it can pass the 30s foreground cap. Printed first, flushed, so
# a killed run has already said why.
FOREGROUND_CAP_NOTICE = (
    "test-cupcake-policies: ~20-35s (176 `cupcake eval` spawns, ~237 CPU-seconds).\n"
    "test-cupcake-policies: THIS CAN EXCEED A 30s FOREGROUND CAP. Run it in the background;\n"
    "test-cupcake-policies: a kill at 30s is the cap, NOT a hang and NOT a policy failure."
)


# Harnesses spell a tool `Bash` or `bash`, so a policy reads the name through `lower(...)` and
# compares it with lowercase literals, or calls `commands.is_tool`, which lowercases both sides.
# On 2026-12-01 `cfg_only_edit` in no_rust_edit_without_frida_proof.rego compared the lowercased
# `tool_name` with "Edit", never held, and only an opa case on that one rule caught it in CI. These
# read every policy instead.
TOOL_NAME_CASED_LITERAL_RE = re.compile(
    r'\b\w*tool_name\w*\s*(?:==|!=)\s*"[^"]*[A-Z][^"]*"'
    r'|"[^"]*[A-Z][^"]*"\s*(?:==|!=)\s*\w*tool_name\w*\b'
    r'|\b\w*tool_name\w*\s+in\s+\{[^}]*"[^"]*[A-Z][^"]*"'
)
TOOL_NAME_RAW_READ_RE = re.compile(r'(?<!lower\()object\.get\(input,\s*"tool_name"|\binput\.tool_name\b')


def tool_name_spelling_violations(root: Path) -> list[str]:
    found = []
    for path in sorted((root / ".cupcake").glob("**/*.rego")):
        rel = path.relative_to(root)
        if rel.parts[1] == "tests" or path.name.endswith("_test.rego"):
            continue
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            code = line.split("#", 1)[0]
            if TOOL_NAME_CASED_LITERAL_RE.search(code) or TOOL_NAME_RAW_READ_RE.search(code):
                found.append(f"{rel}:{n}: {line.strip()}")
    return found


def run_tool_name_spelling_checks() -> None:
    bad = tool_name_spelling_violations(REPO_ROOT)
    if bad:
        raise AssertionError(
            "a tool name compared or read without lowercasing (use `commands.tool_name(input)` with a"
            " lowercase literal, or `commands.is_tool(input, ...)`):\n" + "\n".join(bad)
        )
    samples = {
        'tool_name == "Edit"': True,
        'lower_tool_name != "Write"': True,
        'tool_name in {"edit", "Write"}': True,
        'object.get(input, "tool_name", "")': True,
        'x := input.tool_name': True,
        'tool_name == "edit"': False,
        'lower(object.get(input, "tool_name", ""))': False,
        'commands.is_tool(input, "Bash")': False,
    }
    for text, want in samples.items():
        got = bool(TOOL_NAME_CASED_LITERAL_RE.search(text) or TOOL_NAME_RAW_READ_RE.search(text))
        if got != want:
            raise AssertionError(f"tool-name spelling check judged {text!r} {got}, expected {want}")


PYTHON_EXEC_FIXTURE_DIR = REPO_ROOT / ".cupcake" / "tests" / "fixtures" / "python_exec"
PYTHON_EXEC_FIXTURE_ENV = (("CUPCAKE_PYTHON_EXEC_PATH", str(PYTHON_EXEC_FIXTURE_DIR)),)
READ_ONLY_PY_FIXTURE = PYTHON_EXEC_FIXTURE_DIR / "fixture_reads_stdout.py"
GUARD_TEST_SUITE = Path.home() / ".config" / "cupcake" / "tests" / "check_background_tails.py"


def guard_test_suite_cases() -> list[PolicyCase]:
    """The global guards' test suite refused on 2026-11-16, run through the real signal. It is
    admitted only because it is committed in that repo's `HEAD`, so these cases need the repo."""
    if not GUARD_TEST_SUITE.is_file():
        print(f"skip: committed guard test suite cases ({GUARD_TEST_SUITE} absent)")
        return []
    return [
        PolicyCase("allow-committed-guard-test-suite", f"python3 {GUARD_TEST_SUITE}", True),
        # Refused for its `git status` and `git diff`: a `~` cd into the guard repo, then the
        # suite by its relative path.
        PolicyCase(
            "allow-guard-test-suite-after-git-status-and-diff",
            f"cd ~/.config/cupcake && git status --short && git diff --stat && timeout 28 "
            f"python3 tests/{GUARD_TEST_SUITE.name} | tail -2",
            True,
        ),
        # A diff that writes the suite keeps the refusal.
        PolicyCase(
            "deny-guard-test-suite-after-git-diff-output",
            f"cd ~/.config/cupcake && git diff --output=tests/{GUARD_TEST_SUITE.name} && "
            f"python3 tests/{GUARD_TEST_SUITE.name}",
            False,
            "python file write from Bash",
        ),
        # The same file is scanned like any other script when the command could rewrite it.
        PolicyCase(
            "deny-guard-test-suite-beside-a-write-tool",
            f"cp /tmp/p.py /tmp/q.py; python3 {GUARD_TEST_SUITE}",
            False,
            "python file write from Bash",
        ),
    ]


def main() -> int:
    print(FOREGROUND_CAP_NOTICE, flush=True)
    # Cap cores and threads before the first evaluation (scripts/check-cupcake-courtesy.py).
    import sys

    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import cpu_courtesy

    cpu_courtesy.apply("test-cupcake-policies")
    # Cheapest first: a signal that cannot be exec'd silently turns its policies off.
    run_signal_executable_checks()
    run_rulebook_signal_path_checks()
    run_host_platform_signal_checks()
    run_worktree_branches_signal_checks()
    run_current_branch_signal_checks()
    run_orphaned_rego_suites()
    run_tool_name_spelling_checks()
    run_runtime_evidence_signal_checks()
    cases = [
        PolicyCase("allow-rtk", "rtk ls", True),
        # Commit and lint gates: closed without `authorize commit`, open with it. The transcript
        # cases are in scripts/test-commit-authorization-signal.py.
        PolicyCase(
            "deny-commit-without-authorization",
            "git commit -m 'feat: x'",
            False,
            "ask the user to reply with exactly: `authorize commit`",
            commit_authorization=False,
        ),
        PolicyCase(
            "deny-worktree-commit-without-authorization",
            "git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate commit -m 'x'",
            False,
            "`authorize commit`",
            commit_authorization=False,
        ),
        PolicyCase("allow-commit-with-authorization", "git commit -m 'feat: x'", True),
        PolicyCase(
            "deny-chained-commit-with-authorization",
            "git add -A && git commit -m 'feat: x'",
            False,
            "does not commit without",
        ),
        PolicyCase(
            "deny-cargo-fmt-without-authorization",
            "cargo fmt -p er-quickload",
            False,
            "Lints and formatters run only when the user is about to commit",
            commit_authorization=False,
        ),
        PolicyCase(
            "deny-comment-caps-fix-without-authorization",
            "python3 scripts/check-comment-caps.py --fix crates/er-quickload/src/lib.rs",
            False,
            "Lints and formatters run only when the user is about to commit",
            commit_authorization=False,
        ),
        PolicyCase("allow-cargo-fmt-with-authorization", "cargo fmt -p er-quickload -- --check", True),
        PolicyCase(
            "allow-comment-caps-selftest-without-authorization",
            "python3 scripts/check-comment-caps.py --selftest",
            True,
            commit_authorization=False,
        ),
        PolicyCase(
            "allow-cargo-test-without-authorization",
            "cargo test -p er-soulsformats",
            True,
            commit_authorization=False,
        ),
        # block_compositor_input_injection: the injector's name in a Python string, as a variable or
        # as a grep pattern presses nothing; the heredoc case arrives on one line, which `opa test`
        # never sees.
        PolicyCase(
            "allow-python-read-naming-the-key-injector-in-a-string",
            "cd /home/banon/.claude/projects/-home-banon-projects-er-mods-rs && python3 -c \"\n"
            "import json\n"
            "f='44f2512c-0c9b-4a14-b6dd-08e699f72a6e.jsonl'\n"
            "for l in open(f,encoding='utf-8',errors='replace'):\n"
            f"  if '{FOCUS_PRESS_TOOL}' not in l: continue\n"
            "  print(l[:200])\n"
            '" | head -30',
            True,
        ),
        PolicyCase(
            "allow-python-variable-named-like-the-key-injector",
            f"python3 -c \"{FOCUS_PRESS_TOOL} = row['wepType']; print({FOCUS_PRESS_TOOL})\"",
            True,
        ),
        PolicyCase(
            "allow-python-heredoc-variable-named-like-the-key-injector",
            f"python3 - <<'EOF'\n{FOCUS_PRESS_TOOL} = row['wepType']\nprint({FOCUS_PRESS_TOOL})\nEOF",
            True,
        ),
        PolicyCase(
            "allow-grep-for-the-key-injector",
            f"grep -rn {FOCUS_PRESS_TOOL} scripts/ | head -20",
            True,
        ),
        PolicyCase(
            "deny-key-injector-after-a-conjunction",
            f"sleep 1 && {FOCUS_PRESS_TOOL} x",
            False,
            UNTARGETED_PRESS_REASON,
        ),
        PolicyCase(
            "deny-key-injector-inside-a-shell-wrapper",
            f"bash -c '{FOCUS_PRESS_TOOL} x'",
            False,
            UNTARGETED_PRESS_REASON,
        ),
        # no_grep_for_build_errors: a grep over `ls` output beside an er-builds-* script is not a
        # build judged by grep; a cargo build piped into grep is.
        PolicyCase(
            "allow-grep-over-ls-beside-builds-named-script",
            "ls scripts | grep -i -E 'er-builds|er-mechanics|ash' ; "
            "python3 scripts/er-builds-ash-choice.py --help 2>&1 | head -40",
            True,
        ),
        PolicyCase(
            "deny-grep-over-cargo-check-output",
            "cargo check -p er-quickload 2>&1 | grep -E 'error' -A6 | head -20",
            False,
            "A build reports success or failure ONCE",
        ),
        # A grep filtering git's path list inside a substitution is not a grep over the gate's
        # output. The crate named does not exist, because check-stages.py reads a real crate path
        # in this file as an input of the policy stage.
        PolicyCase(
            "allow-gate-reading-a-git-path-list-filtered-in-a-substitution",
            "files=$( (git diff --name-only 72ef6a9b; git ls-files --others --exclude-standard) "
            "| sort -u | grep -E '^(crates/er-shade-fixture|crates/er-compiler-fixture|scripts)/' "
            "| while read f; do [ -f \"$f\" ] && echo \"$f\"; done ); echo \"$files\" | wc -l; "
            "python3 scripts/check-comment-caps.py $files; echo \"exit=$?\"",
            True,
        ),
        PolicyCase(
            "allow-gate-taking-a-filtered-git-path-list-as-arguments",
            "python3 scripts/check-comment-caps.py "
            "$(git diff --name-only 72ef6a9b | grep -E '^(crates/er-shade-fixture|scripts)/'); "
            "echo \"exit=$?\"",
            True,
        ),
        PolicyCase(
            "deny-build-in-a-substitution-whose-output-is-grepped",
            "echo $(cargo build 2>&1) | grep error",
            False,
            "A build reports success or failure ONCE",
        ),
        PolicyCase(
            "allow-local-shell-vars-before-commands-with-coarse-ast",
            "run_id=$(date +%Y%m%d-%H%M%S)\n"
            "log_dir=\"target/runtime-probe/profile-portrait-capture-measure-$run_id\"\n"
            "mkdir -p \"$log_dir\"\n"
            "touch .auto/run_profile_portrait_capture_once\n"
            "nohup ./.auto/measure.sh > \"$log_dir/measure.out\" 2> \"$log_dir/measure.err\" &\n"
            "pid=$!\n"
            "echo \"$pid\" > \"$log_dir/measure.pid\"\n"
            "echo \"$log_dir\"",
            True,
            None,
            {
                "command_ast": {
                    "parse_ok": True,
                    "statements": [
                        {
                            "env_setting": True,
                            "command_name": "mkdir",
                        }
                    ],
                }
            },
        ),
        PolicyCase(
            "allow-shell-variable-bookkeeping",
            "./scripts/check-no-timeouts.py\nrc=$?\necho \"$rc\"",
            True,
        ),
        PolicyCase(
            "allow-ast-shell-variable-bookkeeping",
            "rc=$?",
            True,
            None,
            {
                "command_ast": {
                    "parse_ok": True,
                    "statements": [
                        {
                            "env_setting": True,
                            "command_name": None,
                        }
                    ],
                }
            },
        ),
        PolicyCase(
            "allow-flattened-shell-variable-bookkeeping",
            "set +e false rc=$? set -e echo \"$rc\"",
            True,
        ),
        PolicyCase(
            "allow-python-heredoc-with-overbroad-affected-root",
            "python3 - <<'PY'\nprint(1)\nPY",
            True,
            extra_event={"affected_parent_directories": ["/"]},
        ),
        PolicyCase(
            "allow-repo-cupcake-system-path-not-absolute-system",
            "opa check .cupcake/system .cupcake/policies/claude/builtins/protected_paths.rego",
            True,
        ),
        # BUILTIN-protected-paths-parent vs a Rust file authored through a heredoc. Live only: the
        # engine's `whitespace_normalization` turns newlines into spaces, so a prose "Install"
        # beside a `///` once read as a destructive verb on `/`. Verbs must stand in command
        # position. Under `build-support/`, not `crates/`, so the Frida gate does not answer.
        PolicyCase(
            "allow-rust-doc-comment-heredoc-with-prose-verb",
            "cat > build-support/demo.rs <<'EOF'\n"
            "/// Install the detour into the game image.\n"
            "///\n"
            "/// Truncate the log first; the caller moves the old one aside.\n"
            "pub fn install_hook() {}\n"
            "EOF",
            True,
        ),
        PolicyCase(
            "allow-markdown-heredoc-naming-an-absolute-path-in-prose",
            "cat > docs/demo.md <<'EOF'\n"
            "Install the binary to /usr/local/bin when you are done.\n"
            "EOF",
            True,
        ),
        PolicyCase(
            "deny-root-recursive-delete",
            "rm -rf /",
            False,
            "would be affected by operation on",
        ),
        # The separator is written out: this runner skips scripts/cupcake-hook.sh, which rewrites
        # an unquoted newline to "; ".
        PolicyCase(
            "deny-root-delete-after-heredoc-terminator",
            "git commit -q -F - <<'EOF'\n"
            "message text with a bare / in it\n"
            "EOF\n"
            "; rm -rf /",
            False,
            "would be affected by operation on",
        ),
        PolicyCase(
            "deny-sudo-prefixed-root-delete",
            "sudo rm -rf /",
            False,
            "would be affected by operation on",
        ),
        # --- Destructive payloads inside a shell wrapper --------
        #
        # Live only: the preprocessor reads a quoted payload as a path operand of `bash`, so
        # `affected_parent_directories` carries ["<cwd>/rm -rf "], never "/", and only the live
        # engine supplies that field. Assembled from parts so this file holds no literal root delete.
        PolicyCase(
            "deny-bash-c-double-quoted-root-delete",
            'bash -c "' + ROOT_DELETE + '"',
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-bash-c-single-quoted-root-delete",
            "bash -c '" + ROOT_DELETE + "'",
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-sh-c-root-delete",
            "sh -c '" + ROOT_DELETE + "'",
            False,
            "inside a shell-wrapper payload",
        ),
        # fish is this box's interactive shell.
        PolicyCase(
            "deny-fish-c-root-delete",
            "fish -c '" + ROOT_DELETE + "'",
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-sudo-wrapped-root-delete",
            "sudo bash -c '" + ROOT_DELETE + "'",
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-xargs-wrapped-root-delete",
            "xargs -I{} sh -c '" + ROOT_DELETE + "'",
            False,
            "inside a shell-wrapper payload",
        ),
        # Nesting terminates at three levels; two is the deepest literal quoting
        # reaches without escapes, and escaped quotes are stripped before the
        # split, so `bash -c "bash -c \"...\""` cannot recurse further.
        PolicyCase(
            "deny-nested-wrapper-root-delete",
            "bash -c \"bash -c '" + ROOT_DELETE + "'\"",
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-wrapped-root-glob-delete",
            "bash -c 'rm -rf /*'",
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-wrapped-root-recursive-chmod",
            "bash -c 'chmod -R 777 /'",
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-wrapped-find-root-delete",
            "bash -c 'find / -name x -delete'",
            False,
            "inside a shell-wrapper payload",
        ),
        PolicyCase(
            "deny-wrapped-root-delete-in-second-segment",
            "bash -c 'echo hi; " + ROOT_DELETE + "'",
            False,
            "inside a shell-wrapper payload",
        ),
        # ... and the over-approximations the rule must not make. A payload that
        # destroys something outside every protected path stays allowed: the
        # ancestor `/` must not turn every absolute operand into a root
        # operation.
        PolicyCase("allow-wrapped-read-of-root", "bash -c 'ls /'", True),
        PolicyCase("allow-wrapped-relative-delete", "bash -c 'rm -rf target/x'", True),
        PolicyCase(
            "allow-wrapped-absolute-delete-outside-protected-paths",
            "bash -c 'rm -rf /home/banon/scratch'",
            True,
        ),
        PolicyCase(
            "allow-wrapped-absolute-copy-outside-protected-paths",
            "bash -c 'cp a.txt /home/banon/b.txt'",
            True,
        ),
        # The unwrapped `cp file ~` is allowed (the preprocessor does not expand
        # the tilde, so it reports `<cwd>/~`), and the wrapped form must not be
        # held to a stricter standard than the command it wraps.
        PolicyCase("allow-wrapped-copy-into-home", "bash -c 'cp file ~'", True),
        # A benign wrapped build stays allowed. Scoped with `-p` so the scoped-cargo guard does
        # not answer instead.
        PolicyCase(
            "allow-wrapped-build",
            "bash -c 'cargo build --release -p er-quickload'",
            True,
        ),
        PolicyCase("allow-echo-of-a-root-delete", "echo '" + ROOT_DELETE + "'", True),
        # --- Known-open residue, pinned so it is visible ---------------------
        #
        # Allowed on purpose. If one goes red the rule got stronger: flip the pin, never delete it.
        #
        # 1. A payload the decomposition cannot read was allowed here. It is closed now: the
        #    Frida gate refuses a program the shell computes (`bash -c $CMD` runs whatever `CMD`
        #    holds, as `eval "$line"` does), after an agent edited crate sources through a
        #    `while ... eval ...` loop.
        PolicyCase(
            "deny-opaque-wrapper-payload",
            "bash -c $CMD",
            False,
            "computes at run time",
        ),
        PolicyCase(
            "deny-substituted-wrapper-payload",
            "bash -c $(echo hi)",
            False,
            "computes at run time",
        ),
        # 2. Three levels of escaped nesting: escaped quotes are stripped before the split, so the
        #    innermost payload never becomes a text of its own. The decomposition terminates.
        PolicyCase(
            "known-open-triple-nested-escaped-wrapper-payload",
            "bash -c \"bash -c 'bash -c \\\"" + ROOT_DELETE + "\\\"'\"",
            True,
        ),
        # 3. `ssh host '<program>'` is not decomposed: the payload runs on another machine.
        PolicyCase("known-open-remote-shell-payload", "ssh host '" + ROOT_DELETE + "'", True),
        # 4. An interpreter payload that destroys the root without naming a protected path.
        #    BUILTIN-protected-paths-script is mention-based; widening it to ancestors would deny
        #    `python3 -c "print('/')"`.
        PolicyCase(
            "known-open-interpreter-payload-targeting-root",
            "python3 -c \"import shutil; shutil.rmtree('/')\"",
            True,
        ),
        # 5. A tilde or $home target, wrapped or not: the preprocessor expands neither, and the
        #    wrapper rule is no stricter than what it wraps.
        PolicyCase("known-open-wrapped-tilde-delete", "bash -c 'rm -rf ~'", True),
        PolicyCase("known-open-unwrapped-tilde-delete", "rm -rf ~", True),
        # The real preprocessor reports ["<cwd>/$(rm", "/)"]; separator_trimmed_dir trims the `)`.
        PolicyCase(
            "deny-root-delete-inside-command-substitution",
            "echo $(" + ROOT_DELETE + ")",
            False,
            "would be affected by operation on",
        ),
        PolicyCase(
            "deny-git-push-on-main",
            "git push",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-git-push-main-from-feature",
            "git push origin HEAD:main",
            False,
            "Do not push directly to main",
        ),
        # A push with a game up that no live agent launch owns: the pre-push hook will not close
        # it, so the push cannot get past check.sh. Through the real `elden_ring_game_live` signal.
        PolicyCase(
            "deny-git-push-while-an-unowned-game-is-live",
            "git push origin fix/x",
            False,
            "no live er-run-branch.py launch owns it",
            extra_env=(
                ("ELDEN_RING_GAME_LIVE_OVERRIDE",
                 "[er-teardown] game health: pid=2014928 threads=125 -> running"),
                ("ELDEN_RING_AGENT_RUN_OVERRIDE", ""),
            ),
        ),
        # The same game as a live agent launch is the hook's to close (scripts/er-pre-push-clear.py),
        # so this guard stays quiet; the push guard still refuses the unauthorized push.
        PolicyCase(
            "push-while-an-agent-launch-is-live-is-left-to-the-hook",
            "git push origin fix/x",
            False,
            absent_text="no live er-run-branch.py launch owns it",
            extra_env=(
                ("ELDEN_RING_GAME_LIVE_OVERRIDE",
                 "[er-teardown] game health: pid=2014928 threads=125 -> running"),
                ("ELDEN_RING_AGENT_RUN_OVERRIDE", "br-20261027-210646-679a"),
            ),
        ),
        # Shapes `git_block_main_push` lets through (feature branch, worktree, rename refspec,
        # deletion); `git_block_any_push` denies every unauthorized push, so these assert the deny.
        PolicyCase(
            "any-push-guard-denies-feature-branch-push",
            "git push -u origin guard/no-direct-main-push",
            False,
            "The agent does not push",
        ),
        PolicyCase("deny-stale-origin-main-rebase", "git rebase origin/main", False, "origin/main is stale or could not be verified", extra_event={"signals": {"origin_main_oids": "a" * 40 + " " + "b" * 40}}),
        PolicyCase("allow-fresh-origin-main-rebase", "git rebase origin/main", True, extra_event={"signals": {"origin_main_oids": "a" * 40 + " " + "a" * 40}}),
        PolicyCase("deny-stale-force-with-lease", "git push --force-with-lease origin feature/x", False, "origin/main is stale or could not be verified", extra_event={"signals": {"origin_main_oids": "a" * 40 + " " + "b" * 40}}),
        # Worktree-target exception: `git -C <registered non-main worktree>` from a session on main.
        PolicyCase(
            "allow-git-c-commit-nonmain-worktree-from-main-session",
            'git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate commit -m "ok"',
            True,
            extra_event={
                "signals": {
                    "current_branch": "main\n",
                    "worktree_branches": WORKTREE_FIXTURE,
                }
            },
        ),
        PolicyCase(
            "deny-git-c-commit-unregistered-path-from-main-session",
            'git -C /tmp/not-a-worktree commit -m "bad"',
            False,
            "Do not commit unless",
            extra_event={
                "signals": {
                    "current_branch": "main\n",
                    "worktree_branches": WORKTREE_FIXTURE,
                }
            },
        ),
        # A worktree of another repository, resolved by the unpinned signal from that repository's
        # own git (2026-12-01: a ~/.config/cupcake worktree was denied from this repo on main).
        PolicyCase(
            "allow-git-c-commit-other-repo-nonmain-worktree-from-main-session",
            f'git -C {OTHER_REPO_WORKTREE} commit -m "ok"',
            True,
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-git-c-commit-other-repo-main-worktree-from-main-session",
            f'git -C {OTHER_REPO_MAIN} commit -m "bad"',
            False,
            "Do not commit unless",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-git-c-commit-non-worktree-dir-from-main-session",
            f'git -C {OTHER_REPO_PLAIN_DIR} commit -m "bad"',
            False,
            "Do not commit unless",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # A worktree mid-rebase, resolved by the unpinned signal (2026-12-03, session 9853a628).
        PolicyCase(
            "allow-git-c-commit-worktree-mid-rebase-of-feature-from-main-session",
            f'git -C {OTHER_REPO_REBASING_WT} commit -m "ok"',
            True,
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "allow-git-c-commit-worktree-mid-apply-rebase-of-feature-from-main-session",
            f'git -C {OTHER_REPO_APPLY_REBASING_WT} commit -m "ok"',
            True,
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-git-c-commit-worktree-mid-rebase-of-main-from-main-session",
            f'git -C {REBASE_MAIN_WT} commit -m "bad"',
            False,
            "Do not commit unless",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-git-c-commit-detached-worktree-no-rebase-from-main-session",
            f'git -C {OTHER_REPO_DETACHED_WT} commit -m "bad"',
            False,
            "Do not commit unless",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "any-push-guard-denies-git-c-push-from-nonmain-worktree",
            "git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate push -u origin feature/portrait-stats-crate",
            False,
            "The agent does not push",
            extra_event={
                "signals": {
                    "current_branch": "main\n",
                    "worktree_branches": WORKTREE_FIXTURE,
                }
            },
        ),
        PolicyCase(
            "deny-git-c-push-main-refspec-from-nonmain-worktree",
            "git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate push origin HEAD:main",
            False,
            "Do not push directly to main",
            extra_event={
                "signals": {
                    "current_branch": "main\n",
                    "worktree_branches": WORKTREE_FIXTURE,
                }
            },
        ),
        # Source:destination refspec exception: an explicit non-main destination cannot update main.
        PolicyCase(
            "any-push-guard-denies-refspec-rename",
            "git push origin origin/refactor/drop-dead-gates:refs/heads/split/drop-dead-gates",
            False,
            "The agent does not push",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # ... and every main destination stays denied through it. push_targets_main
        # is a separate blocked_push_context rule, so no exception can reach it.
        PolicyCase(
            "deny-git-push-refspec-to-refs-heads-main-from-main-session",
            "git push origin origin/refactor/drop-dead-gates:refs/heads/main",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # `heads/main` resolves to refs/heads/main on the remote; from a feature branch only
        # push_targets_main catches it.
        PolicyCase(
            "deny-git-push-refspec-to-heads-main-from-feature-branch",
            "git push origin HEAD:heads/main",
            False,
            "Do not push directly to main",
        ),
        PolicyCase(
            "deny-git-push-refspec-rename-chained-with-main-push",
            "git push origin origin/a:refs/heads/split/a && git push origin main",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # Deletion pushes, read by pushes_target_only_deletions in token operations rather than a
        # regex, because a regex can crash the wasm runtime and silence every policy.
        PolicyCase(
            "any-push-guard-denies-deletion-refspec",
            "git push origin :refs/heads/split/a",
            False,
            "The agent does not push",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "any-push-guard-denies-delete-option",
            "git push origin --delete refactor/experiments-split",
            False,
            "The agent does not push",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "any-push-guard-denies-delete-of-multiple-branches",
            "git push origin --delete stale/one stale/two",
            False,
            "The agent does not push",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # Every main spelling stays denied; the last runs from a feature branch, where only
        # push_targets_main (no exception guard) can catch it.
        PolicyCase(
            "deny-git-push-delete-option-main-from-main-session",
            "git push origin --delete main",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-git-push-deletion-refspec-main-from-main-session",
            "git push origin :refs/heads/main",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-git-push-delete-option-main-from-feature-branch",
            "git push origin --delete heads/main",
            False,
            "Do not push directly to main",
        ),
        # A deletion mixed with any other push is not vouched for: the count-match
        # is taken across the whole command.
        PolicyCase(
            "deny-git-push-deletion-chained-with-bare-push",
            "git push origin --delete stale/one && git push",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # An option the parser does not read leaves the command unrecognised, so
        # `--force` alongside a deletion fails closed rather than riding along.
        PolicyCase(
            "deny-git-push-force-with-delete-option",
            "git push --force origin --delete stale/one",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # A second operand the parser never read must not be vouched for.
        PolicyCase(
            "deny-git-push-refspec-with-second-operand-from-main-session",
            "git push origin origin/a:refs/heads/split/a origin/b:refs/heads/split/b",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # --- Shell-wrapper payloads ------
        #
        # A payload inside `bash -c '...'` must have a command position for the git guards. Run on
        # the real binary, which compiles to WASM, as well as under `opa test`.
        PolicyCase(
            "deny-bash-c-single-quoted-push-main",
            "bash -c 'git push origin main'",
            False,
            "Do not push directly to main",
        ),
        PolicyCase(
            "deny-sh-c-double-quoted-push-main",
            'sh -c "git push origin main"',
            False,
            "Do not push directly to main",
        ),
        PolicyCase(
            "deny-bash-lc-push-head-to-main",
            "bash -lc 'git push origin HEAD:main'",
            False,
            "Do not push directly to main",
        ),
        PolicyCase(
            "deny-zsh-c-push-main",
            'zsh -c "git push origin main"',
            False,
            "Do not push directly to main",
        ),
        PolicyCase(
            "deny-nested-wrapper-push-main",
            "bash -c 'bash -c \"git push origin main\"'",
            False,
            "Do not push directly to main",
        ),
        PolicyCase(
            "deny-bash-c-bare-push-from-main-session",
            "bash -c 'git push'",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # An exception cannot vouch for a command that also hides a push in a
        # wrapper: the count-match spans every executed text at once.
        PolicyCase(
            "deny-explicit-upstream-push-chained-with-wrapped-bare-push",
            "git push -u origin feature/x && bash -c 'git push'",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # ... and the refspec-rename exception still works through a wrapper,
        # which is what makes the decomposition symmetric rather than just stricter.
        PolicyCase(
            "any-push-guard-denies-wrapped-refspec-rename",
            "bash -c 'git push origin origin/a:refs/heads/split/a'",
            False,
            "The agent does not push",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-wrapped-refspec-to-main-from-main-session",
            "bash -c 'git push origin origin/a:refs/heads/main'",
            False,
            "Do not push directly to main",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        # A payload the guard cannot read must not become an implicit allow.
        PolicyCase(
            "deny-unreadable-wrapper-payload-naming-git-and-push",
            "bash -c $GIT_PUSH_CMD",
            False,
            "cannot read",
        ),
        # ... but an opaque wrapper outside the git guards' jurisdiction is noise to them. The
        # Frida gate refuses it as a program the shell computes, so the case asserts the git
        # guards stay quiet.
        PolicyCase(
            "git-guards-quiet-on-unreadable-wrapper-payload-unrelated-to-git",
            "bash -c $BUILD_CMD",
            False,
            "computes at run time",
            absent_text="cannot read",
        ),
        # Siblings that shared the same anchor construction.
        PolicyCase(
            "deny-bash-c-commit-from-main-session",
            "bash -c 'git commit -m bad'",
            False,
            "Do not commit unless",
            extra_event={"signals": {"current_branch": "main\n"}},
        ),
        PolicyCase(
            "deny-bash-c-force-push-when-origin-main-stale",
            "bash -c 'git push --force origin feature/x'",
            False,
            "origin/main is stale or could not be verified",
            extra_event={"signals": {"origin_main_oids": "a" * 40 + " " + "b" * 40}},
        ),
        PolicyCase(
            "deny-bash-c-rebase-onto-stale-origin-main",
            "sh -c \"git rebase origin/main\"",
            False,
            "origin/main is stale or could not be verified",
            extra_event={"signals": {"origin_main_oids": "a" * 40 + " " + "b" * 40}},
        ),
        PolicyCase(
            "deny-bash-c-commit-skipping-hooks",
            "bash -c 'git commit " + "--no" + "-verify -m bad'",
            False,
            "are not permitted",
        ),
        # --- Quoted text is not an executed payload --------------------------
        #
        # A memory body, commit message or doc that quotes a guarded command on its own line
        # executes nothing, and a guard must stay describable in the repo that enforces it.
        PolicyCase(
            "allow-bd-memory-body-quoting-the-guarded-command",
            '$HOME/.local/bin/bd remember --key wrapper-bypass "before\ngit push origin main\nafter"',
            True,
        ),
        PolicyCase(
            "allow-commit-message-naming-the-guarded-command",
            'git commit -m "guard: block git push origin main via wrappers"',
            True,
        ),
        PolicyCase(
            "allow-commit-message-with-the-guarded-command-on-its-own-line",
            'git commit -m "guard: close the wrapper bypass\n\ngit push origin main was invisible\n"',
            True,
        ),
        PolicyCase(
            "allow-heredoc-documenting-the-guarded-command",
            "cat > docs/guards.md <<'EOF'\ngit push origin main\nEOF",
            True,
        ),
        PolicyCase(
            "allow-echo-of-the-guarded-command",
            'echo "git push origin main"',
            True,
        ),
        # A message that names the bypass form: splitting on `'` alone finds a span after
        # `bash -c `, so without a nesting check the body reads as an executed payload.
        PolicyCase(
            "allow-commit-message-quoting-the-wrapper-bypass-form",
            'git commit -m "the bypass form was bash -c \'git push origin main\'"',
            True,
        ),
        PolicyCase(
            "allow-commit-message-quoting-the-bypass-form-inverted-quotes",
            "git commit -m 'the bypass form was bash -c \"git push origin main\"'",
            True,
        ),
        # One apostrophe in a double-quoted body must not desynchronise the
        # quote parity and drop the whole command back to its raw form, where
        # the line-anchored mention would be denied again.
        PolicyCase(
            "allow-bd-memory-body-with-an-apostrophe",
            '$HOME/.local/bin/bd remember --key k "it\'s about this:\ngit push origin main\nend"',
            True,
        ),
        # `python3 -c` takes a Python program, not shell.
        PolicyCase(
            "allow-python-dash-c-string-literal-naming-the-command",
            "python3 -c 'print(\"git push origin main\")'",
            True,
        ),
        # Neutralising a quoted span blanks its command-position characters
        # rather than deleting it, so a quoted operand still parses.
        PolicyCase(
            "any-push-guard-denies-git-c-push-with-quoted-worktree-path",
            'git -C "/home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate" push -u origin feature/portrait-stats-crate',
            False,
            "The agent does not push",
            extra_event={
                "signals": {
                    "current_branch": "main\n",
                    "worktree_branches": WORKTREE_FIXTURE,
                }
            },
        ),
        # Fail-closed fallbacks: command substitution runs even inside double
        # quotes, so such a text keeps its raw form and the anchors keep matching.
        PolicyCase(
            "deny-command-substitution-running-a-push-to-main",
            'echo "$(git push origin main)"',
            False,
            "Do not push directly to main",
        ),
        # Allowed here only because this runner skips scripts/cupcake-hook.sh, which rewrites a
        # shell-read heredoc's newlines to `; ` so production denies it (measured 2026-08-31).
        # scripts/test-cupcake-delivered-shape.py asserts the denial through the shim and this
        # divergence.
        PolicyCase(
            "direct-eval-only-shell-read-heredoc-push-main-denied-in-production",
            "bash <<'EOF'\ngit push origin main\nEOF",
            True,
        ),
        PolicyCase(
            "deny-destructive-parent-root",
            "rm -rf /",
            False,
            "would be affected by operation on /",
            extra_event={"affected_parent_directories": ["/"]},
        ),
        # An `=` inside a quoted argument is not an env assignment.
        PolicyCase(
            "allow-equals-in-quoted-grep",
            'rtk grep -n "FOO=bar|PROTON=x" .auto/runtime_probe.sh',
            True,
        ),
        PolicyCase(
            "allow-equals-in-double-quoted-echo",
            'echo "PATH=/usr/bin works"',
            True,
        ),
        PolicyCase(
            "allow-equals-in-heredoc-body",
            "python3 - <<'PY'\nimport os\nFOO=os.getpid()\nPY",
            True,
        ),
        # Quoted semicolons are not command separators (no command_ast supplied
        # at runtime, so the quote-stripping fallback must handle these).
        PolicyCase(
            "allow-semicolon-in-double-quoted-commit",
            'git commit -m "fix a; fix b"',
            True,
        ),
        PolicyCase(
            "allow-semicolon-in-python-dash-c",
            'python3 -c "import sys; print(sys.version)"',
            True,
        ),
        PolicyCase(
            "allow-semicolon-in-single-quoted-arg",
            "bd remember --key k 'first clause; second clause'",
            True,
        ),
        # Backslash-escaped quotes inside a quoted message must not desync the
        # quote-stripping (a commit message that quotes example commands).
        PolicyCase(
            "allow-escaped-quotes-with-semicolons",
            'git commit -m "guard ignores quotes; e.g. python3 -c \\"a; b\\" works"',
            True,
        ),
        # Heredoc bodies are interpreter input; their semicolons are not shell
        # separators (e.g. python statement separators inside python3 - <<'PY').
        PolicyCase(
            "allow-heredoc-body-with-semicolons",
            "python3 - <<'PY'\nimport os; print(os.getpid()); print(1)\nPY",
            True,
        ),
        # RTK read-only guard: native tool words inside quoted arguments or
        # heredoc bodies are not native invocations and must be allowed.
        PolicyCase(
            "allow-rtk-words-in-quoted-arg",
            'bd remember --key k "please find and grep the list"',
            True,
        ),
        PolicyCase(
            "allow-rtk-words-in-commit-message",
            'git commit -m "find and ls the files"',
            True,
        ),
        PolicyCase(
            "allow-rtk-words-in-heredoc-body",
            "python3 - <<'PY'\n# find grep ls git status in body\nprint('find grep ls')\nPY",
            True,
        ),
        PolicyCase(
            "deny-steam-applaunch-elden-ring",
            "steam -applaunch 1245620",
            False,
            "blocked this Elden Ring launch command",
        ),
        PolicyCase(
            "deny-steam-rungameid-elden-ring",
            "steam steam://rungameid/1245620",
            False,
            "blocked this Elden Ring launch command",
        ),
        PolicyCase(
            "deny-xdg-open-steam-run-elden-ring",
            "xdg-open steam://run/1245620",
            False,
            "blocked this Elden Ring launch command",
        ),
        # block_manual_pgrep: on WSL2 with Windows Steam, Steam and the game run as Windows
        # processes visible only via tasklist.exe, so pgrep reports them down.
        PolicyCase(
            "deny-manual-pgrep-steam",
            "pgrep -x steam",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-manual-pgrep-start-protected-detection",
            "pgrep -x start_protected_game.exe",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-manual-pgrep-piped",
            "true | pgrep steam",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-manual-pgrep-command-substitution",
            "echo $(pgrep -c steam)",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-manual-pgrep-bash-c-quoted",
            "bash -c 'pgrep -x steam >/dev/null && echo up'",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-runtime-preflight-pgrep-game-processes",
            "if pgrep -x eldenring.exe >/dev/null || pgrep -x start_protected_game.exe >/dev/null; then echo 'already running'; exit 2; fi",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-python-subprocess-pgrep-quoted-arg",
            "python3 - <<'PY'\n"
            "import subprocess, os\n"
            "names=['eldenring.exe','start_protected_game.exe']\n"
            "for name in names:\n"
            "    p=subprocess.run(['pgrep','-x',name], text=True, capture_output=True)\n"
            "    print(name, p.returncode)\n"
            "PY",
            False,
            "manual pgrep is blocked",
        ),
        # The WSL-aware Steam helper's pgrep is inside the script, not the command.
        PolicyCase(
            "allow-steam-running-helper",
            "bash scripts/steam-running.sh",
            True,
        ),
        # bd only records text: a single bd invocation with pgrep inside quoted text is exempt.
        PolicyCase(
            "allow-bd-close-reason-mentioning-pgrep",
            '$HOME/.local/bin/bd close er-effects-rs-aaa --reason "launch-guard'
            ' allow-test keeps pgrep -x start_protected_game.exe detection green"',
            True,
        ),
        # A chained bash -c batch of bd closes is not a single bd invocation.
        PolicyCase(
            "deny-chained-bash-c-bd-close-batch-mentioning-pgrep",
            "bash -c '\"$HOME/.local/bin/bd\" close er-effects-rs-aaa --reason"
            ' "keeps pgrep -x start_protected_game.exe detection green" &&'
            " \"$HOME/.local/bin/bd\" close er-effects-rs-bbb --reason \"second\"'",
            False,
            "manual pgrep is blocked",
        ),
        # ... and a bd text command chained with a real pgrep still denies.
        PolicyCase(
            "deny-bd-close-then-chained-pgrep",
            '$HOME/.local/bin/bd close er-effects-rs-aaa --reason "done" && pgrep -x steam',
            False,
            "manual pgrep is blocked",
        ),
        # git records the commit message, it never executes it. Live, because the engine collapses
        # heredoc newlines to spaces. The commit gate refuses a heredoc message, so those cases
        # assert only that the pgrep guard adds no denial.
        PolicyCase(
            "commit-gate-denies-heredoc-message-mentioning-pgrep-pgrep-guard-quiet",
            "git commit -F - <<'EOF'\n"
            "preflight: stop probing the process table by name\n\n"
            "The preflight called pgrep -x steam directly, which false-negatives\n"
            "on this WSL2 + Windows-Steam box. It now sources\n"
            "scripts/steam-running.sh and calls steam_running instead.\n"
            "EOF",
            False,
            "does not commit without",
            absent_text="blocked a manual pgrep",
        ),
        PolicyCase(
            "allow-git-commit-dash-m-message-mentioning-pgrep",
            'git commit -m "preflight: drop the raw pgrep -x steam probe in'
            ' favour of scripts/steam-running.sh"',
            True,
        ),
        PolicyCase(
            "commit-gate-denies-cat-heredoc-substitution-mentioning-pgrep-pgrep-guard-quiet",
            "git add -A && git commit -m \"$(cat <<'EOF'\n"
            "guard: stop calling pgrep -x steam in the runtime preflight\n\n"
            "scripts/steam-running.sh is the sanctioned WSL-aware check.\n"
            'EOF\n)"',
            False,
            "does not commit without",
            absent_text="blocked a manual pgrep",
        ),
        # ... and the message carve-out must never launder an executing probe.
        PolicyCase(
            "deny-git-commit-heredoc-then-chained-pgrep",
            "git commit -F - <<'EOF'\n"
            "guard: drop the raw pgrep -x steam probe\n"
            "EOF\n"
            "pgrep -x steam",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-git-commit-heredoc-unquoted-tag",
            "git commit -F - <<EOF\n"
            "guard: drop the raw pgrep -x steam probe\n"
            "EOF",
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-bash-c-wrapped-git-commit-heredoc-pgrep",
            "bash -c \"git commit -F - <<'EOF'\n"
            "guard: drop the raw pgrep -x steam probe\n"
            "EOF\n"
            '"',
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-git-commit-message-command-substitution-pgrep",
            'git commit -m "$(pgrep -x steam)"',
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-git-commit-dash-m-then-chained-pgrep",
            'git commit -m "guard: drop the raw process probe" && pgrep -x steam',
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "deny-git-commit-unquoted-pgrep-token",
            "git commit -am pgrep",
            False,
            "manual pgrep is blocked",
        ),
        # Word-boundary: a filename/word merely containing "pgrep" is not a pgrep
        # command token and must not be denied.
        PolicyCase(
            "allow-mypgreptool-word-not-pgrep",
            "./mypgreptool --version",
            True,
        ),
        # The pgrep guard stands down on native Linux only, where pgrep sees Steam and Proton; WSL
        # and an unclassified host still refuse.
        PolicyCase(
            "allow-native-linux-pgrep-process-listing",
            REPORTED_PROCESS_LISTING,
            True,
            extra_env=(("CUPCAKE_HOST_PLATFORM_OVERRIDE", "native"),),
        ),
        PolicyCase(
            "deny-wsl-pgrep-process-listing",
            REPORTED_PROCESS_LISTING,
            False,
            "manual pgrep is blocked",
        ),
        PolicyCase(
            "allow-native-linux-pgrep-steam",
            "pgrep -x steam",
            True,
            extra_env=(("CUPCAKE_HOST_PLATFORM_OVERRIDE", "native"),),
        ),
        PolicyCase(
            "deny-unknown-host-pgrep-steam",
            "pgrep -x steam",
            False,
            "host_platform signal: unknown",
            extra_env=(("CUPCAKE_HOST_PLATFORM_OVERRIDE", "unknown"),),
        ),
        # `ER-EFFECTS-NO-GREP-FOR-BUILD-ERRORS` end to end: its token operations run as wasm.
        PolicyCase(
            "deny-cargo-check-piped-into-grep",
            "timeout 28 cargo check -p er-quickload 2>&1 | grep -E 'error' -A6 | head -20; "
            'echo "--- clean ---"',
            False,
            "as its EXIT CODE",
        ),
        PolicyCase(
            "allow-cargo-tree-piped-into-grep",
            "cargo tree -i serde | grep serde",
            True,
        ),
        # A quoted-tag heredoc body is literal, so a build-into-grep quoted in it builds nothing.
        # Newlines arrive as spaces; the `; ` after the terminator is what scripts/cupcake-hook.sh
        # writes.
        PolicyCase(
            "allow-heredoc-message-quoting-a-substitution-build",
            "cat > target/msg.txt <<'EOF'\nfix: quote `echo $(cargo build 2>&1) | grep error` in docs\nEOF",
            True,
        ),
        PolicyCase(
            "deny-build-grep-after-a-substitution-heredoc-body",
            "cat > target/msg.txt <<'EOF'\nfix: quote `echo $(date)` in docs\nEOF; "
            "cargo build -p er-quickload 2>&1 | grep error",
            False,
            "as its EXIT CODE",
        ),
        PolicyCase(
            "deny-push-after-a-backtick-heredoc-body",
            "cat > target/msg.txt <<'EOF'\nfix: quote `echo $(date)` in docs\nEOF; git push origin main",
            False,
            "The agent does not push",
        ),
        PolicyCase(
            "deny-push-after-a-backtick-heredoc-body-without-the-shim",
            "cat > target/msg.txt <<'EOF'\nfix: quote `echo $(date)` in docs\nEOF\ngit push origin main",
            False,
            "The agent does not push",
        ),
        PolicyCase(
            "deny-push-on-a-heredoc-opener-line",
            "cat > target/msg.txt <<'EOF' ; git push origin main\nfix: quote `x` in docs\nEOF",
            False,
            "The agent does not push",
        ),
        # 2026-10-14: a script whose name ends in `build` writes a character build, so grepping
        # its help is not adjudicating a compile; the repo's DLL build wrapper still is.
        PolicyCase(
            "allow-grep-over-help-of-weapon-build-script",
            "timeout 20 python3 scripts/er-weapon-build.py --help | grep -A2 -- --fight",
            True,
        ),
        PolicyCase(
            "deny-dll-build-wrapper-piped-into-grep",
            "bash scripts/er-build-dlls.sh er-quickload | grep -i error",
            False,
            "as its EXIT CODE",
        ),
        # 2026-10-16: a repo script's report filtered by subject is not a build adjudicated by
        # grep, while the same script grepped for a verdict still is. The deny case spells the
        # verdict in capitals against a lowercase pattern, so it fails here if the wasm runtime
        # does not honour the `(?i:...)` group the interpreter does.
        PolicyCase(
            "allow-repo-script-report-filtered-by-subject",
            "python3 scripts/check-overlay-theme.py --selftest 2>&1 | tail -2; "
            "python3 scripts/check-overlay-theme.py --report | "
            """awk -F'[][]' '{split($1,a,":"); print a[1]" "$2}' | sort | uniq -c | """
            "rg 'hotkey|watermark|invasion-path|duel'",
            True,
        ),
        PolicyCase(
            "deny-repo-script-grepped-for-a-verdict",
            "python3 scripts/check-overlay-theme.py --report | sort | uniq -c | rg FAIL",
            False,
            "as its EXIT CODE",
        ),
        PolicyCase(
            "deny-pgrep-then-proton-start-protected-launch",
            "pgrep -x start_protected_game.exe >/dev/null; proton run /tmp/start_protected_game.exe",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-proton-start-protected-game",
            "proton run /tmp/start_protected_game.exe",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-wine-start-protected-game",
            "wine /opt/er/start_protected_game.exe",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-dot-slash-start-protected-game",
            "./start_protected_game.exe",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        # Naming the EAC launcher as data is not a launch: deny needs the name somewhere it could
        # be executed.
        PolicyCase(
            "allow-bd-remember-quoted-binary-path-naming-eac-launcher",
            '"$HOME/.local/bin/bd" remember "er-stale-run-sentinel compared'
            " start_protected_game.exe (24 chars) verbatim against"
            " /proc/<pid>/comm, which the kernel truncates at 15 chars, so that"
            " entry could never match any process; run bash"
            ' scripts/er-stale-run-sentinel.sh --selftest" --key'
            " stale-sentinel-comm-truncation-2026-08-04",
            True,
        ),
        PolicyCase(
            "allow-echo-prose-naming-eac-launcher",
            "echo 'the sentinel detects start_protected_game.exe; never launch"
            " it from bash or proton wrappers'",
            True,
        ),
        PolicyCase(
            "allow-python-c-string-literal-naming-eac-launcher",
            "python3 -c \"print('sentinel comm entry:"
            " start_protected_game.exe truncated to 15 chars')\"",
            True,
        ),
        # ... and naming-as-data must not become a launch bypass: an inert first
        # statement does not launder a launch in the second, and an inert head
        # does not make a pipe inert.
        PolicyCase(
            "deny-echo-prose-then-setsid-bare-launcher",
            "echo 'do not run start_protected_game.exe from bash'; setsid"
            " start_protected_game.exe",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-echo-launcher-name-piped-into-shell",
            "echo 'start_protected_game.exe' | bash",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        # Read-only /proc comm scans may name the EAC launcher inside quoted string literals.
        PolicyCase(
            "allow-proc-comm-scan-heredoc-naming-eac-launcher",
            "python3 - <<'PY'\n"
            "import glob\n"
            "names = ('steam', 'eldenring.exe', 'start_protected_game.exe')\n"
            "found = {n: False for n in names}\n"
            "for path in glob.glob('/proc/[0-9]*/comm'):\n"
            "    try:\n"
            "        comm = open(path).read().strip()\n"
            "    except OSError:\n"
            "        continue\n"
            "    if comm in names:\n"
            "        found[comm] = True\n"
            "for n in names:\n"
            "    print(n, 'up' if found[n] else 'down')\n"
            "PY",
            True,
            extra_tool_input={
                "description": "Report Steam/eldenring/EAC launcher process state from /proc"
            },
        ),
        PolicyCase(
            "allow-proc-comm-scan-python-c-naming-eac-launcher",
            "python3 -c 'import glob; print(any(open(p).read().strip() =="
            ' "start_protected_game.exe" for p in glob.glob("/proc/[0-9]*/comm")))\'',
            True,
        ),
        # Exact /proc cleanup/teardown for stale Elden Ring/EAC launcher
        # processes is allowed: it names the protected launcher only as data,
        # reads /proc, and sends signals to exact matching pids without
        # launching the named executable.
        PolicyCase(
            "allow-proc-comm-scan-sigterm-sigkill-cleanup-naming-eac-launcher",
            "python3 - <<'PY'\n"
            "import glob, os, signal\n"
            "names = {'eldenring.exe', 'start_protected_game.exe'}\n"
            "for path in glob.glob('/proc/[0-9]*/comm'):\n"
            "    try:\n"
            "        pid = int(path.split('/')[2])\n"
            "        comm = open(path).read().strip()\n"
            "    except (OSError, ValueError):\n"
            "        continue\n"
            "    if comm in names:\n"
            "        for sig in (signal.SIGTERM, signal.SIGKILL):\n"
            "            try:\n"
            "                os.kill(pid, sig)\n"
            "            except OSError:\n"
            "                pass\n"
            "PY",
            True,
        ),
        # Editing a repo file whose text names the EAC launcher is not a launch: refusal logic and
        # safety docs name it. A shell heredoc, not inline python, which `no_python_file_write`
        # refuses for its own reason.
        PolicyCase(
            "allow-heredoc-writing-docstring-naming-eac-launcher",
            "cat > scripts/frida-dump-module.py <<'EOF'\n"
            '"""Dump a module out of the running game.\n'
            "\n"
            "* Offline `eldenring.exe` ONLY. Refuses `start_protected_game.exe` / EAC, like the\n"
            "  sibling `frida-nudge.py`.\n"
            '"""\n'
            "EOF",
            True,
            extra_tool_input={"description": "Rewrite the docstring that names the EAC launcher"},
        ),
        # ... but a pipe on the heredoc redirection line feeds the output to a shell, so a printed
        # path really executes.
        PolicyCase(
            "deny-python-heredoc-edit-piped-into-shell",
            "python3 - <<'PY' | bash\n"
            "print(\"'/opt/er/start_protected_game.exe'\")\n"
            "PY",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-python-heredoc-edit-plus-subprocess-launch",
            "python3 - <<'PY'\n"
            "from pathlib import Path\n"
            "import subprocess\n"
            "Path('scripts/frida-dump-module.py').write_text('# start_protected_game.exe')\n"
            "subprocess.run(['wine', '/opt/er/start_protected_game.exe'])\n"
            "PY",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        # ... but the /proc mention must never become a launch bypass.
        PolicyCase(
            "deny-proc-scan-heredoc-with-subprocess-launch",
            "python3 - <<'PY'\n"
            "import subprocess\n"
            "print(open('/proc/1/comm').read())\n"
            "subprocess.run(['wine', 'start_protected_game.exe'])\n"
            "PY",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-proc-scan-heredoc-trailing-quoted-launch",
            "python3 - <<'PY'\n"
            "print(open('/proc/1/comm').read())\n"
            "PY\n"
            "setsid '/opt/er/start_protected_game.exe'",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-direct-start-protected-game",
            "/tmp/start_protected_game.exe",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-ersc-dll-copy-bundle",
            "cp -f /tmp/ersc.dll target/release/ersc.dll",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        # A commit message may mention ersc.dll. The heredoc form is refused by the commit gate,
        # so it asserts only that the bundling guard stays quiet.
        PolicyCase(
            "allow-git-commit-message-mentioning-ersc-dll",
            'git commit -am "loader precedence: a resident'
            ' ersc.dll wins over the env hint; never stage it into target/"',
            True,
        ),
        PolicyCase(
            "commit-gate-denies-heredoc-message-mentioning-ersc-dll-bundling-guard-quiet",
            'git add -A && git commit -m "$(cat <<\'EOF\'\n'
            "guard: document that a resident ersc.dll wins over the env hint\n\n"
            "The bundling rule still blocks staging ersc.dll into release artifacts.\n"
            'EOF\n)"',
            False,
            "does not commit without",
            absent_text="Seamless Co-op DLL bundling",
        ),
        PolicyCase(
            "deny-cp-seamless-ersc-dll-to-dist",
            "cp SeamlessCoop/ersc.dll dist/",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        PolicyCase(
            "deny-git-commit-chained-quoted-ersc-copy",
            "git commit -m \"note\" && cp 'SeamlessCoop/ersc.dll' dist/",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        # A `bd remember` body mentioning ersc.dll, through `$HOME/.local/bin/bd`. Deny needs a real
        # verb: "stage"/"tar"/"rar" hide inside "target"/"startup"/"library".
        PolicyCase(
            "allow-bd-remember-home-var-mentioning-ersc-dll",
            "$HOME/.local/bin/bd remember \"SAVE-DISABLE INTERCEPTION STRATEGY:"
            " swallow the SL submit and fake the status poll. Also above any path"
            " redirection so it works identically under Seamless Co-op (ersc.dll"
            " redirects paths, not the SL submit). Nothing is staged into the"
            ' target/ bundle." --key'
            " save-disable-strategy-swallow-SL-submit-fake-status-poll-2026-07-28",
            True,
        ),
        PolicyCase(
            "allow-git-commit-message-mentioning-ersc-dll-seamless-compat",
            'git commit -m "docs: record that ersc.dll redirects save paths under'
            ' Seamless Co-op; nothing is staged into target/"',
            True,
        ),
        PolicyCase(
            "allow-echo-prose-mentioning-ersc-dll",
            "echo 'ersc.dll is a compatibility target; it is never archived into"
            " the target/ bundle'",
            True,
        ),
        # ... while real staging/packaging stays denied.
        PolicyCase(
            "deny-cp-ersc-dll-into-me3-profile",
            'cp -f "/mnt/c/SteamLibrary/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll"'
            " /home/banon/Elden/profile/ersc.dll",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        PolicyCase(
            "deny-mv-quoted-ersc-dll-into-target-bundle",
            "mv 'SeamlessCoop/ersc.dll' target/release-bundle/",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        PolicyCase(
            "deny-redirect-write-target-ersc-dll",
            "cat vendor/seamless-coop-v1.9.9/SeamlessCoop/ersc.dll > target/release/ersc.dll",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        # Restoring the user's game-installed co-op DLL (same-path rename that
        # only strips the repo's .er-quickload-staged suffix) is the opposite of
        # bundling and is allowed.
        PolicyCase(
            "allow-mv-restore-staged-ersc-dll-same-gameinstall-path",
            "mv -f '/mnt/c/SteamLibrary/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll.er-quickload-staged'"
            " '/mnt/c/SteamLibrary/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll'",
            True,
        ),
        # ... but the same staged source moved to any other destination denies.
        PolicyCase(
            "deny-mv-staged-ersc-dll-into-target-bundle",
            "mv -f '/mnt/c/SteamLibrary/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll.er-quickload-staged'"
            " 'target/release-bundle/ersc.dll'",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        # A read-only interpreter scan of the installed DLL, path unquoted, is allowed.
        PolicyCase(
            "allow-python-scan-gameinstall-ersc-dll-unquoted-operand",
            "python3 scripts/pe_export_dump.py"
            " /mnt/c/SteamLibrary/steamapps/common/ELDEN\\ RING/Game/SeamlessCoop/ersc.dll",
            True,
        ),
        # ... while a repo-relative operand (the staging-script shape) denies.
        PolicyCase(
            "deny-python-script-repo-relative-ersc-dll-operand",
            "python3 scripts/pe_export_dump.py SeamlessCoop/ersc.dll",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        # Verb tokens need a word boundary: `sha256sum` starts with the interpreter token `sh`, and
        # this read-only hash compare writes nothing.
        PolicyCase(
            "allow-sha256sum-compare-staged-and-gameinstall-ersc-dll",
            'G="/home/banon/.local/share/Steam/steamapps/common/ELDEN RING/Game/SeamlessCoop"\n'
            'sha256sum "$G/ersc.dll.er-quickload-staged" /home/banon/Elden/ersc.dll'
            " | sed 's|/home/banon|~|'",
            True,
        ),
        # A bare read-only stat/listing of an ersc.dll path (no copy/archive
        # verb, no interpreter, no redirect) must always allow.
        PolicyCase(
            "allow-stat-gameinstall-ersc-dll",
            'stat "/home/banon/.local/share/Steam/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll"',
            True,
        ),
        PolicyCase(
            "allow-ls-la-gameinstall-ersc-dll",
            "ls -la /home/banon/Elden/ersc.dll",
            True,
        ),
        # The restore exemption needs the whole command to be one `mv` with two quoted operands,
        # so anything chained onto it, even `ls -la`, is denied.
        PolicyCase(
            "deny-mv-restore-staged-ersc-dll-chained-with-ls",
            "mv -f '/mnt/c/SteamLibrary/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll.er-quickload-staged'"
            " '/mnt/c/SteamLibrary/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll'"
            " && ls -la '/mnt/c/SteamLibrary/steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll'",
            False,
            "blocked this Seamless Co-op DLL bundling command",
        ),
        PolicyCase(
            "allow-quoted-forbidden-launch-note",
            "echo 'do not run steam -applaunch 1245620'",
            True,
        ),
        # bd only records text, even when its prose says "bash" or "python".
        PolicyCase(
            "allow-bd-create-mentioning-eac-launcher",
            '/home/banon/.local/bin/bd create "me3 launch path" -d "me3 Linux'
            " launch via bash scripts must not use forbidden forms (steam"
            ' -applaunch / steam:// URLs / start_protected_game.exe)." -t task -p 1',
            True,
        ),
        PolicyCase(
            "allow-bd-remember-mentioning-eac-launcher",
            "/home/banon/.local/bin/bd remember --key k 'never launch"
            " start_protected_game.exe from bash or python wrappers'",
            True,
        ),
        PolicyCase(
            "allow-bd-create-mentioning-steam-applaunch-appid",
            '/home/banon/.local/bin/bd create "launch policy" -d "steam'
            ' -applaunch 1245620 is a forbidden form; drive it from bash probes" -t task',
            True,
        ),
        # The bd exemption must not leak to chained or indirected launches.
        PolicyCase(
            "deny-bd-chained-proton-start-protected",
            '/home/banon/.local/bin/bd create "note" -d "text" && proton run'
            " /tmp/start_protected_game.exe",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-bd-chained-python-c-start-protected",
            '/home/banon/.local/bin/bd create "note" -d "text"; python3 -c'
            " 'import subprocess; subprocess.run([\"proton\",\"run\",\"start_protected_game.exe\"])'",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-bash-c-start-protected-game",
            "bash -c '/opt/er/start_protected_game.exe'",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-ctx-execute-python-steam-applaunch",
            "",
            False,
            "blocked this Elden Ring launch command",
            {"language": "python", "code": "import subprocess; subprocess.run(['steam','-applaunch','1245620'])"},
            tool_name="ctx_execute",
        ),
        PolicyCase(
            "deny-heredoc-python-start-protected",
            "python3 - <<'PY'\nimport subprocess\nsubprocess.run(['proton','run','start_protected_game.exe'])\nPY",
            False,
            "blocked this Elden Ring EAC launcher command",
        ),
        PolicyCase(
            "deny-ctx-execute-python-ersc-copy",
            "",
            False,
            "blocked this Seamless Co-op DLL bundling command",
            {"language": "python", "code": "import shutil; shutil.copy2('SeamlessCoop/ersc.dll', 'target/release/ersc.dll')"},
            tool_name="ctx_execute",
        ),
        PolicyCase(
            "allow-mutating-git-branch-delete",
            "git branch -d merged-topic",
            True,
        ),
        # A real rtk invocation with a native word in a quoted arg stays allowed.
        PolicyCase(
            "allow-rtk-grep-quoted-find",
            'rtk grep "find"',
            True,
        ),
        # No authoring scripts into /tmp (artifacts to /tmp are fine).
        PolicyCase(
            "deny-write-script-into-tmp",
            "",
            False,
            "authoring a script into /tmp",
            {"file_path": "/tmp/ghidra_scripts/Foo.java", "content": "class Foo {}"},
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "deny-edit-py-script-into-tmp",
            "",
            False,
            "authoring a script into /tmp",
            {"file_path": "/tmp/scratch/tool.py"},
            include_timeout=False,
            tool_name="Edit",
        ),
        PolicyCase(
            "allow-write-data-artifact-into-tmp",
            "",
            True,
            None,
            {"file_path": "/tmp/claude/dump_funcs.tsv", "content": "a\tb"},
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "allow-write-script-into-repo",
            "",
            True,
            None,
            {"file_path": str(REPO_ROOT / "scripts" / "ghidra" / "Foo.java"), "content": "class Foo {}"},
            include_timeout=False,
            tool_name="Write",
        ),
        # Extracting a committed file is not authoring it; appending a hand-written line is. The
        # append is `echo` so `bash_no_python_file_write` does not answer first.
        PolicyCase(
            "allow-git-show-rev-path-into-scratchpad",
            "git show main:.cupcake/tests/teardown_must_relaunch_test.rego > "
            "/tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad/old_test.rego",
            True,
        ),
        PolicyCase(
            "deny-git-show-into-tmp-then-append",
            "git show main:scripts/probe.sh > /tmp/probe.sh && echo 'exit 0' >> /tmp/probe.sh",
            False,
            "authoring a script into /tmp",
        ),
        # C a decompiler wrote is data, redirected absolutely or after `cd`; a script or
        # hand-written C in the scratchpad is refused, from Bash or a Write.
        PolicyCase(
            "allow-decompile-redirect-into-scratchpad-c",
            "python3 scripts/ghidra/mcp_query.py getDecompiledCode --params '{\"address\":\"1404275e0\"}'"
            " | jq -r .result > /tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad/"
            "chractionflag-1162.c",
            True,
        ),
        PolicyCase(
            "allow-cd-scratchpad-relative-decompile-c",
            "cd /tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad"
            " && jq -r .result hksenv-1162.json > hksenv-1162.c && wc -l hksenv-1162.c",
            True,
        ),
        PolicyCase(
            "deny-cd-scratchpad-relative-heredoc-py",
            "cd /tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad"
            " && cat > probe.py <<'EOF'\nprint(1)\nEOF",
            False,
            "authoring a script into /tmp",
        ),
        PolicyCase(
            "deny-cd-scratchpad-relative-echo-c",
            "cd /tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad"
            " && echo 'int main(void) { return 0; }' > probe.c",
            False,
            "authoring a script into /tmp",
        ),
        PolicyCase(
            "allow-write-decompiler-output-c-into-scratchpad",
            "",
            True,
            None,
            {
                "file_path": "/tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad/f1406832a0.c",
                "content": "/* WARNING: Unknown calling convention */\n\nvoid FUN_1406832a0(longlong param_1)\n\n"
                "{\n  undefined4 uVar1;\n\n  uVar1 = *(undefined4 *)(param_1 + 0xf4);\n  return;\n}\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "deny-write-hand-written-c-into-scratchpad",
            "",
            False,
            "authoring a script into /tmp",
            {
                "file_path": "/tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad/probe.c",
                "content": "#include <stdio.h>\n\nint main(void) { return 0; }\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        # A write target spelled through a variable bound to /tmp earlier in the command. Live,
        # because `commands.variable_reference` is token arithmetic the wasm runtime must agree with.
        PolicyCase(
            "deny-heredoc-script-into-scratchpad-through-variable",
            "cd /home/banon/projects/er-mods-rs && "
            "S=/tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad && "
            "cat > $S/probe_ash.py <<'EOF'\nimport sys\nEOF",
            False,
            "authoring a script into /tmp",
        ),
        PolicyCase(
            "deny-redirect-script-through-braced-variable",
            "S=/tmp/work; echo 'exit 0' > ${S}/probe.sh",
            False,
            "authoring a script into /tmp",
        ),
        PolicyCase(
            "deny-redirect-script-through-variable-with-quoted-value",
            "export S=\"/tmp/work\"; echo 'exit 0' >> \"$S/probe.sh\"",
            False,
            "authoring a script into /tmp",
        ),
        PolicyCase(
            "allow-redirect-data-artifact-through-tmp-variable",
            "S=/tmp/work; echo hi > $S/notes.txt",
            True,
        ),
        # `ER-EFFECTS-TRANSCRIPT-WRITE-GUARD`, live: the push authorization is read from the session
        # transcript, so the agent may read transcripts and never rewrite one.
        PolicyCase(
            "deny-write-tool-on-session-transcript",
            "",
            False,
            "Session transcripts under ~/.claude/projects",
            {"file_path": "/home/u/.claude/projects/-home-u-repo/abc.jsonl", "content": "{}"},
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "deny-redirect-into-session-transcript",
            "echo '{}' >> /home/u/.claude/projects/-home-u-repo/abc.jsonl",
            False,
            "Session transcripts under ~/.claude/projects",
        ),
        PolicyCase(
            "allow-reading-session-transcript",
            "jq -c . /home/u/.claude/projects/-home-u-repo/abc.jsonl 2>/dev/null",
            True,
        ),
        PolicyCase(
            "allow-write-tool-on-auto-memory",
            "",
            True,
            None,
            {"file_path": "/home/u/.claude/projects/-home-u-repo/memory/MEMORY.md", "content": "x"},
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "allow-write-log-into-tmp",
            "",
            True,
            None,
            {"file_path": "/tmp/run.log", "content": "ok"},
            include_timeout=False,
            tool_name="Write",
        ),
        # `ER-EFFECTS-COMMENT-CAPS-GUARD`, live, so the policy is proven under the WASM runtime.
        # Aimed at a `.py` file: `no_rust_edit_without_frida_proof` refuses `.rs` under `crates/`
        # without a Frida measurement, which CI never has.
        PolicyCase(
            "deny-write-shouted-word-into-a-comment",
            "",
            False,
            "shouted word going into a comment",
            {
                "file_path": str(REPO_ROOT / "scripts" / "probe-example.py"),
                "content": "# this is NOT the same pointer\ndef f():\n    pass\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "allow-write-backticked-mnemonic-in-a-comment",
            "",
            True,
            None,
            {
                "file_path": str(REPO_ROOT / "scripts" / "probe-example.py"),
                "content": "# the x86 `NOT` instruction, quoted\ndef f():\n    pass\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        # Fenced code in a Rust comment is code, which `scripts/check-comment-caps.py` drops. Fences
        # count only in Rust; under `build-support/` for the Frida reason above.
        PolicyCase(
            "allow-edit-fenced-listing-in-a-rust-module-doc",
            "",
            True,
            None,
            {
                "file_path": str(REPO_ROOT / "build-support" / "probe-example.rs"),
                "old_string": "//! x\n",
                "new_string": (
                    "//! ```text\n"
                    "//! 140c59277: 48 8b 4f 08     MOV RCX, [RDI + 0x8]      ; free the node -- on BOTH paths\n"
                    "//! ```\n"
                ),
            },
            include_timeout=False,
            tool_name="Edit",
        ),
        # Its pair: the word below the closing fence is refused.
        PolicyCase(
            "deny-edit-shouted-word-below-a-rust-fence",
            "",
            False,
            "shouted word going into a comment",
            {
                "file_path": str(REPO_ROOT / "build-support" / "probe-example.rs"),
                "old_string": "//! x\n",
                "new_string": (
                    "//! ```text\n"
                    "//! 140c59277: 48 8b 4f 08     MOV RCX, [RDI + 0x8]\n"
                    "//! ```\n"
                    "//! The node is freed on BOTH paths.\n"
                ),
            },
            include_timeout=False,
            tool_name="Edit",
        ),
        # `ER-EFFECTS-NO-TRACKER-REFS-GUARD`, live, like the caps pair. The same branch name in a
        # string is code.
        PolicyCase(
            "deny-write-pull-request-number-into-a-comment",
            "",
            False,
            "Comments carry no beads ids, PR numbers or branch names",
            {
                "file_path": str(REPO_ROOT / "scripts" / "probe-example.py"),
                "content": "# landed in PR #398, on fix/harness-repl-reach\ndef f():\n    pass\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "allow-write-branch-name-in-a-string",
            "",
            True,
            None,
            {
                "file_path": str(REPO_ROOT / "scripts" / "probe-example.py"),
                "content": "# the fixture's branch\nBRANCH = \"fix/harness-repl-reach\"\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        # Its `tracker_ref_scope` signal asks git whether the gate reads the file: a file outside
        # any checkout, or ignored inside one, is never scanned.
        *(
            PolicyCase(
                name,
                "",
                True,
                None,
                {"file_path": path, "content": "# Rebasing PR #633 onto main is still pending.\n# landed in PR #398\n"},
                include_timeout=False,
                tool_name="Write",
            )
            for name, path in (
                ("allow-write-pull-request-number-outside-every-checkout",
                 "/tmp/cupcake-policy-regression-scratchpad/commit-632-claims.txt"),
                ("allow-write-pull-request-number-into-an-ignored-file",
                 str(REPO_ROOT / "target" / "cupcake-policy-regression" / "probe-example.py")),
            )
        ),
        PolicyCase(
            "deny-write-pull-request-number-into-a-txt-in-the-checkout",
            "",
            False,
            "Comments carry no beads ids, PR numbers or branch names",
            {
                "file_path": str(REPO_ROOT / "scripts" / "probe-example-allowlist.txt"),
                "content": "# Rebasing PR #633 onto main is still pending.\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        # AskUserQuestion is never denied: PreToolUse add_context/ask no-op to allow in this build.
        # The advisory reminder is block_askuserquestion_reminder.rego (UserPromptSubmit).
        PolicyCase(
            "allow-askuserquestion-questionnaire",
            "",
            True,
            None,
            {"questions": [{"question": "Which?", "header": "H", "options": [{"label": "A"}, {"label": "B"}]}]},
            include_timeout=False,
            tool_name="AskUserQuestion",
        ),
        # --- tool-name case parity, through the live engine ---------------------------------------
        # The harness picks the capitalisation of `tool_name` and harnesses disagree: Claude Code
        # sends `Bash`, other callers send `bash`. Every rule in this rulebook compared the raw
        # string until 2026-09-14, so the lowercase spelling was guarded by none of them. Measured
        # then, against the tree from before the fix: each command below denied under `Bash` and was
        # plainly allowed -- `{}`, exit 0 -- under `bash`.
        #
        # These belong here rather than only in the opa suites for the second half of the same
        # defect: the engine matches each policy's `required_tools` metadata case-sensitively, and a
        # policy that does not route also does not get its `required_signals` gathered (five signals
        # under `Bash`, "No signals required" under `bash`). An opa test cannot see that, because
        # `opa test` never routes anything.
        PolicyCase(
            "deny-push-to-main-under-the-lowercase-tool-name",
            PUSH_TO_MAIN,
            False,
            "Do not push directly to main",
            tool_name="bash",
        ),
        PolicyCase(
            "deny-push-to-main-under-the-claude-code-tool-name",
            PUSH_TO_MAIN,
            False,
            "Do not push directly to main",
            tool_name="Bash",
        ),
        PolicyCase(
            "deny-manual-pgrep-under-the-lowercase-tool-name",
            MANUAL_PGREP,
            False,
            "blocked a manual pg" + "rep",
            tool_name="bash",
        ),
        PolicyCase(
            "deny-manual-pgrep-under-the-claude-code-tool-name",
            MANUAL_PGREP,
            False,
            "blocked a manual pg" + "rep",
            tool_name="Bash",
        ),
        PolicyCase(
            "deny-protected-path-write-under-the-lowercase-tool-name",
            "touch /etc/cupcake-tool-name-case-marker",
            False,
            "System path modification blocked by policy",
            tool_name="bash",
        ),
        PolicyCase(
            "deny-protected-path-write-under-the-claude-code-tool-name",
            "touch /etc/cupcake-tool-name-case-marker",
            False,
            "System path modification blocked by policy",
            tool_name="Bash",
        ),
        # Guards added to main after 2026-09-14 compared the raw string again, and routed only
        # `Bash`. git_block_any_push and git_commit_authorization are the two whose silence costs
        # the most: a push or a commit the user never authorized.
        PolicyCase(
            "deny-branch-push-under-the-lowercase-tool-name",
            "git push -u origin guard/no-direct-main-push",
            False,
            "The agent does not push",
            tool_name="bash",
        ),
        PolicyCase(
            "deny-commit-without-authorization-under-the-lowercase-tool-name",
            "git commit -m 'feat: x'",
            False,
            "ask the user to reply with exactly: `authorize commit`",
            commit_authorization=False,
            tool_name="bash",
        ),
    ]

    # --- ER launcher-name non-execution cases ------------------------------------------------------
    # A launcher script path passed as an argument to a non-executing command stays allowed.
    cases.extend([
        PolicyCase("allow-git-add-launcher-name", "git add scripts/run-vanilla-reload-agentdriven.sh", True),
        PolicyCase("allow-shellcheck-launcher-name", "shellcheck scripts/run-product-continue-direct-probe.sh", True),
    ])

    # --- `ER-EFFECTS-REQUIRE-RUNTIME-EVIDENCE`, through the live engine -----------------------------
    # The verdict is pinned through the signal's override; these assert the wiring (the word
    # denies, the note reaches the refusal, a redirected push is judged on the same word). Which
    # repository the word is about: run_runtime_evidence_signal_checks() and
    # `python3 scripts/cupcake_push_target_repo.py --selftest`.
    evidence_note = "the newest log er-quickload-autoload-debug.log (er_quickload.dll) was built from 5dd9b032, not 92d621cd"
    missing_env = (
        ("CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE", "MISSING"),
        ("CUPCAKE_RUNTIME_EVIDENCE_NOTE_OVERRIDE", evidence_note),
    )
    cases.extend([
        PolicyCase(
            "deny-push-of-game-code-that-has-never-run",
            "git push -u origin feat/x",
            False,
            evidence_note,
            extra_env=missing_env,
        ),
        # The push runs somewhere else, and the verdict is about that somewhere else.
        PolicyCase(
            "deny-push-redirected-to-a-checkout-with-no-evidence",
            "cd /other/worktree && git push -u origin HEAD",
            False,
            evidence_note,
            extra_env=missing_env,
        ),
        # `UNKNOWN` is not `MISSING`, and a redirect the signal cannot resolve produces it.
        PolicyCase(
            "any-push-guard-denies-push-whose-target-the-signal-could-not-resolve",
            "(cd /other/worktree && git push)",
            False,
            "The agent does not push",
            extra_env=(("CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE", "UNKNOWN"),),
        ),
        PolicyCase(
            "any-push-guard-denies-push-when-no-crate-changed-in-the-pushed-checkout",
            "cd /other/worktree && git push -u origin HEAD",
            False,
            "The agent does not push",
            extra_env=(("CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE", "NOTRUNTIME"),),
        ),
        # `no_whole_check_sh`, live (`opa test` links RE2 natively; the engine runs wasm): the
        # command denied, and the same words allowed when a commit message only names them.
        PolicyCase(
            "check-sh-guard-denies-a-stage-run",
            "bash scripts/check.sh --stage lint",
            False,
            "The agent does not run scripts/check.sh",
        ),
        # The pre-push hook run by hand runs check.sh with the marker that lifts its agent-worktree
        # refusal, so it is denied the same way.
        PolicyCase(
            "check-sh-guard-denies-the-pre-push-hook-run-by-hand",
            "bash scripts/hooks/pre-push origin https://example.invalid/x.git < /dev/null",
            False,
            "The agent does not run scripts/check.sh",
        ),
        PolicyCase(
            "allow-commit-message-naming-the-check-script",
            'git commit -m "guard: the agent no longer runs bash scripts/check.sh"',
            True,
        ),
        # `git_block_any_push` on the watched-push helper: naming or printing it is not a push; a
        # run, chained or behind an assignment, is. The printer is a committed script so
        # `bash_no_python_file_write` does not answer.
        PolicyCase(
            "any-push-guard-denies-the-watched-helper-run",
            "git fetch origin && FOO=1 bash scripts/er-push-watched.sh feat/x",
            False,
            "pushes, so the agent does not run it",
        ),
        PolicyCase(
            "allow-printer-handed-the-watched-helper-path",
            "python3 scripts/dll-code-fingerprint.py scripts/er-push-watched.sh:34",
            True,
        ),
        PolicyCase(
            "allow-sed-print-of-the-watched-helper-test",
            "sed -n '20,60p' scripts/test-er-push-watched-ref-carries-work.sh",
            True,
        ),
        # The script is `check.sh` as a whole path component, and `env -C <dir>` is not the program.
        PolicyCase(
            "allow-a-script-whose-name-only-ends-in-check-sh",
            "bash .cupcake/signals/rego_compile_check.sh < /dev/null",
            True,
        ),
        PolicyCase(
            "check-sh-guard-denies-a-run-behind-env-chdir",
            "env -C scripts ./check.sh",
            False,
            "The agent does not run scripts/check.sh",
        ),
        # `me3_launch_needs_windows_binaries_dir`, live: the launch that hung on 2026-10-22 (me3 took
        # the repo's target/ for its Windows binaries), the form the deny offers, and a grep naming it.
        PolicyCase(
            "me3-guard-denies-a-launch-without-windows-binaries-dir",
            "cd /home/banon/projects/er-mods-rs && /home/banon/.local/bin/me3 launch --auto-detect -p /home/banon/Elden/quicksave.me3",
            False,
            "does not name its Windows binaries",
        ),
        PolicyCase(
            "me3-guard-allows-a-launch-naming-windows-binaries-dir",
            "/home/banon/.local/bin/me3 --windows-binaries-dir /home/banon/.local/share/me3/windows-bin launch --auto-detect -p /home/banon/Elden/quicksave.me3",
            True,
        ),
        PolicyCase(
            "me3-guard-allows-a-grep-naming-the-launch",
            'grep -rn "me3 launch" scripts/',
            True,
        ),
        # `cap_parallel_fanout`, live (a `bash -c` payload inside `systemd-run`): the 2026-10-15
        # fan-out before systemd-oomd killed the kitty scope, the capped form, and prose naming it.
        PolicyCase(
            "fanout-guard-denies-the-measured-xargs-run",
            "ls work/*/orig.ll | xargs -n 200 -P 8 python3 $P/pos_slice.py",
            False,
            "fan-out of more than 4 parallel workers",
        ),
        # A committed worker: `bash_no_python_file_write` follows `xargs` to the program it runs.
        PolicyCase(
            "fanout-guard-allows-a-memory-capped-scope",
            'systemd-run --user --scope -p MemoryMax=8G -- bash -c "ls work/*/orig.ll | xargs -n 200 -P 12 python3 scripts/x.py"',
            True,
        ),
        PolicyCase(
            "allow-commit-message-naming-the-fanout",
            'git commit -m "guard: ls work/*/orig.ll | xargs -P 8 python3 pos_slice.py took the terminal down"',
            True,
        ),
    ])

    # --- payload versus command -------------
    #
    # Prose that quotes another command's name is not that command. Live, because `opa test` and
    # the shim disagree about whitespace.
    cases.extend([
        PolicyCase(
            "allow-commit-message-naming-the-teardown-script",
            'git commit -m "fix(guard): teardown_must_relaunch fires on scripts/er-teardown.py in prose"',
            True,
        ),
        PolicyCase(
            "allow-issue-body-naming-the-teardown-script",
            'bd create --description "scripts/er-teardown.py must be paired with a launch"',
            True,
        ),
        PolicyCase(
            "allow-memory-body-quoting-a-python-script-run",
            'bd remember --key trace-tsv "measured with python3 scripts/er-fd-trace.py --tsv ... 12 rows"',
            True,
        ),
        PolicyCase(
            "allow-committed-script-with-a-dotdot-operand",
            "python3 scripts/er-frida-evidence.py --check --out ../trace.tsv",
            True,
        ),
        # ...and every one of those guards still reaches a real invocation.
        PolicyCase(
            "deny-teardown-chained-with-other-work",
            "python3 scripts/er-teardown.py; cargo build -p er-quickload",
            False,
            "teardown that does not relaunch",
        ),
        # A standalone teardown is excused only after a measurement. Both directions, so "the
        # exception works" differs from "the exception never fires".
        PolicyCase(
            "deny-teardown-alone-without-measurement",
            "python3 scripts/er-teardown.py --reason policy-regression",
            False,
            "teardown that does not relaunch",
        ),
        PolicyCase(
            "allow-teardown-alone-after-measurement",
            "python3 scripts/er-teardown.py --reason policy-regression",
            True,
            extra_env=(("ER_FRIDA_EVIDENCE_LOG", str(FRIDA_EVIDENCE_PROVEN)),),
        ),
        # An invalid run has no measurement and must be stopped, so the declared form passes with
        # the verdict absent; chained work and a multi-word reason are refused.
        PolicyCase(
            "allow-invalid-run-teardown-without-measurement",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=invalid-run-build-import-did-not-apply",
            True,
        ),
        PolicyCase(
            "allow-invalid-run-teardown-with-output-trim",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=invalid-run-build-import-did-not-apply 2>&1 | tail -3",
            True,
        ),
        PolicyCase(
            "deny-invalid-run-teardown-then-build",
            "python3 scripts/er-teardown.py --reason=invalid-run-wrong-build; cargo build",
            False,
            "teardown that does not relaunch",
        ),
        PolicyCase(
            "deny-invalid-run-teardown-multi-word-reason",
            'python3 scripts/er-teardown.py --reason="invalid-run-import did not apply"',
            False,
            "teardown that does not relaunch",
        ),
        # The run that stamped a commit must end before its push (check.sh refuses while the game
        # is up). The real `stamped_run` signal runs against a fixture repository and run root.
        PolicyCase(
            "allow-stamped-teardown-after-stamping-run",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=stamped-push-needs-game-closed",
            True,
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_PROVEN),
        ),
        PolicyCase(
            "allow-stamped-teardown-with-output-trim",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=stamped-push-needs-game-closed 2>&1 | tail -3",
            True,
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_PROVEN),
        ),
        # The same allow from a session whose project dir has no `.cupcake`: the signal has to be
        # found in the checkout cupcake runs in, or it prints nothing and the form is refused.
        PolicyCase(
            "allow-stamped-teardown-when-project-dir-has-no-cupcake",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=stamped-a5a9a5f8 | tail -3",
            True,
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_PROVEN)
            + (("CLAUDE_PROJECT_DIR", str(STAMPED_FOREIGN_PROJECT_DIR)),),
        ),
        PolicyCase(
            "deny-stamped-teardown-when-project-dir-has-no-cupcake-and-no-run",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=stamped-a5a9a5f8 | tail -3",
            False,
            "`stamped_run` signal: UNPROVEN no-run",
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_ABSENT)
            + (("CLAUDE_PROJECT_DIR", str(STAMPED_FOREIGN_PROJECT_DIR)),),
        ),
        PolicyCase(
            "deny-stamped-teardown-when-the-run-did-not-stamp-the-tip",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=stamped-push-needs-game-closed",
            False,
            "`stamped_run` signal: UNPROVEN no-evidence",
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_UNSTAMPED),
        ),
        PolicyCase(
            "deny-stamped-teardown-with-no-run-up",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=stamped-push-needs-game-closed",
            False,
            "`stamped_run` signal: UNPROVEN no-run",
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_ABSENT),
        ),
        PolicyCase(
            "deny-stamped-teardown-chained-with-work",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=stamped-push-needs-game-closed; cargo build -p er-quickload",
            False,
            "teardown that does not relaunch",
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_PROVEN),
        ),
        PolicyCase(
            "deny-undeclared-reason-even-with-a-stamping-run",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py"
            " --reason=push-needs-game-closed",
            False,
            "teardown that does not relaunch",
            extra_event=STAMPED_RUN_EVENT,
            extra_env=stamped_run_env(STAMPED_RUNS_PROVEN),
        ),
        # argparse prints usage and exits before any teardown code runs, like `--status`.
        PolicyCase(
            "allow-teardown-help",
            "python3 scripts/er-teardown.py --help 2>&1 | head -15",
            True,
        ),
        PolicyCase(
            "allow-teardown-short-help",
            "python3 scripts/er-teardown.py -h",
            True,
        ),
        PolicyCase(
            "deny-teardown-help-then-a-real-teardown",
            "python3 scripts/er-teardown.py --help; python3 scripts/er-teardown.py; cargo build",
            False,
            "teardown that does not relaunch",
        ),
        # `NAME=/path` before a script. Live, because the name test is `indexof`/`substring`/`split`
        # arithmetic the WASM build has to agree with.
        PolicyCase(
            "allow-teardown-then-scratchpad-profile-user-launcher",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py > /dev/null 2>&1;"
            " ME3_PROFILE=/tmp/claude-1000/-home-banon-projects-er-mods-rs/"
            "e7edaee5-d1da-4868-ab95-fa3613643f52/scratchpad/er-sky-sun.me3"
            " /home/banon/Elden/launch.sh -o"
            " > /tmp/claude-1000/-home-banon-projects-er-mods-rs/"
            "e7edaee5-d1da-4868-ab95-fa3613643f52/scratchpad/er-sky-sun-launch.log 2>&1",
            True,
        ),
        # The user asked for the game to be closed: refused on 2026-10-16 for want of a Frida
        # measurement on a run that was never a Frida session. These go through the real
        # `user_asked_teardown` signal and its transcript walk, not a stubbed word.
        PolicyCase(
            "allow-teardown-alone-the-user-asked-for",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=user-asked-close",
            True,
            extra_event=TEARDOWN_ASKED_EVENT,
        ),
        PolicyCase(
            "deny-teardown-alone-the-user-did-not-ask-for",
            "python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=user-asked-close",
            False,
            "teardown that does not relaunch",
            extra_event=TEARDOWN_NOT_ASKED_EVENT,
        ),
        PolicyCase(
            "deny-user-asked-teardown-chained-with-a-build",
            "python3 scripts/er-teardown.py > /dev/null 2>&1; bash scripts/er-build-dlls.sh er-save-game-row",
            False,
            "teardown that does not relaunch",
            extra_event=TEARDOWN_ASKED_EVENT,
        ),
        # A run's runtime evidence excuses no teardown: the `stamped-` form and its `stamped_run`
        # proof end a run that stamped its tip. Pinned through the evidence signal's own override.
        PolicyCase(
            "deny-teardown-alone-on-runtime-evidence-alone",
            "python3 scripts/er-teardown.py --reason=evidence-recorded",
            False,
            "teardown that does not relaunch",
            extra_env=(("CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE", "OK"),),
        ),
        PolicyCase(
            "deny-inline-python-file-write",
            "python3 -c \"open('notes.md','w').write('x')\"",
            False,
            "python file write from Bash",
        ),
        # A committed script in a `.worktrees/<name>/` checkout reached through `$W`, compiled.
        PolicyCase(
            "allow-worktree-script-through-a-variable",
            "cd /home/banon/projects/er-mods-rs && S=/tmp/x; W=.worktrees; "
            "( python3 $W/pr-hook-shim/scripts/test-cupcake-hook-shim.py > $S/hs.log 2>&1; echo done )",
            True,
        ),
        PolicyCase(
            "deny-worktree-traversal-through-a-variable",
            "W=.worktrees; python3 $W/../../tmp/scripts/x.py",
            False,
            "python file write from Bash",
        ),
        # A quoted path is still an operand, and a `-c` elsewhere does not switch the rule off.
        PolicyCase(
            "deny-quoted-scratch-script",
            'python3 "/tmp/claude-1000/scratchpad/patch.py"',
            False,
            "python file write from Bash",
        ),
        PolicyCase(
            "deny-scratch-script-inside-bash-c",
            'bash -c "python3 /tmp/claude-1000/scratchpad/patch.py"',
            False,
            "python file write from Bash",
        ),
        # A python program run by its name. `CUPCAKE_PYTHON_EXEC_PATH` points the signal at two
        # committed fixtures instead of `PATH`.
        PolicyCase(
            "deny-python-program-run-by-name",
            "fixture-python-writes --selftest",
            False,
            "python program run by name",
            extra_env=PYTHON_EXEC_FIXTURE_ENV,
        ),
        PolicyCase(
            "deny-python-program-run-by-name-inside-bash-c",
            'timeout 9 bash -c "fixture-python-writes --selftest"',
            False,
            "python program run by name",
            extra_env=PYTHON_EXEC_FIXTURE_ENV,
        ),
        PolicyCase(
            "deny-python-program-handed-to-python-without-suffix",
            f"python3 {PYTHON_EXEC_FIXTURE_DIR}/fixture-python-writes",
            False,
            "python program run by name",
            extra_env=PYTHON_EXEC_FIXTURE_ENV,
        ),
        PolicyCase(
            "allow-read-only-python-program-run-by-name",
            "fixture-python-reads a b",
            True,
            extra_env=PYTHON_EXEC_FIXTURE_ENV,
        ),
        # A read-only script beside a `sed -n`, a `$(...)` or a `$((...))` is allowed; a `sed` that
        # can write is not.
        PolicyCase(
            "allow-read-only-script-beside-sed-n",
            f"cd {REPO_ROOT} && python3 {READ_ONLY_PY_FIXTURE} target/wrap.log 400 "
            "'2026-11-19 18:52:05' | grep -E 'attack sets|since the start' "
            "| sed -n '1,3p;8,10p;$p' | cut -c1-190",
            True,
        ),
        PolicyCase(
            "allow-read-only-script-beside-a-substitution",
            f"cd {REPO_ROOT}/target && n=$(wc -l < wrap.log); {{ python3 {READ_ONLY_PY_FIXTURE} "
            "wrap.log $n /x '2026-11-19 18:52:05'; tail -n +$((n+1)) -F --pid=2514771 wrap.log "
            f"| gawk -f {REPO_ROOT}/target/stamp_live.awk; }} > wrap.stamped.log",
            True,
        ),
        # A `git` that only prints beside a read-only script is allowed; one that can run another
        # program is not. (A `git checkout` of the fixture under `.cupcake/` is refused earlier by
        # the guard-layer policy.)
        PolicyCase(
            "allow-read-only-script-beside-git-rev-parse",
            f"cd {REPO_ROOT} && git rev-parse HEAD && timeout 25 python3 {READ_ONLY_PY_FIXTURE} "
            "2>&1 | tail -3",
            True,
        ),
        # `git status` runs `core.fsmonitor` by config alone; only `rev-parse` is exempt.
        PolicyCase(
            "deny-read-only-script-beside-git-status",
            f"git status && python3 {READ_ONLY_PY_FIXTURE}",
            False,
            "python file write from Bash",
        ),
        PolicyCase(
            "deny-read-only-script-beside-git-with-a-pager",
            f"git -c core.pager=cat log -1; python3 {READ_ONLY_PY_FIXTURE}",
            False,
            "python file write from Bash",
        ),
        PolicyCase(
            "deny-read-only-script-beside-sed-in-place",
            f"sed -i 's/a/b/' {READ_ONLY_PY_FIXTURE}; python3 {READ_ONLY_PY_FIXTURE}",
            False,
            "python file write from Bash",
        ),
        PolicyCase(
            "deny-read-only-script-beside-sed-w-flag",
            f"python3 {READ_ONLY_PY_FIXTURE} | sed 's/a/b/w out'",
            False,
            "python file write from Bash",
        ),
        PolicyCase(
            "allow-python-program-named-as-an-operand",
            "echo fixture-python-writes",
            True,
            extra_env=PYTHON_EXEC_FIXTURE_ENV,
        ),
        PolicyCase(
            "allow-committed-script-run-directly",
            "./scripts/cupcake_python_script_writes.py --selftest",
            True,
        ),
        # The tail the global Stop guard background_task_needs_tail.rego suggests in this repo:
        # this repo's helper by absolute path, with `--split`.
        PolicyCase(
            "allow-global-tail-suggestion-for-this-repo",
            f"python3 {REPO_ROOT}/scripts/kitty-tail-task.py --split "
            "--title 'tail: cargo build (b1x2y3z4w)' "
            "--file /tmp/claude-1000/-home-banon-projects-er-mods-rs/s/tasks/b1x2y3z4w.output "
            "--file /tmp/w/build.log",
            True,
        ),
        *guard_test_suite_cases(),
    ])

    # --- the Bash spelling of a Rust edit --------------------------
    #
    # A Bash call has no `tool_input.file_path`, so the Frida gate reads the shell spelling of a
    # crate edit itself. The first case is a loop that rewrote four crate sources on 2026-09-21.
    # `run_case` pins the Frida verdict absent.
    cases.extend([
        PolicyCase(
            "deny-bash-sed-in-place-on-a-crate-source",
            "for c in er-refill-all er-npc-possess; do sed -i 's/^const A/pub(crate) const A/' crates/$c/src/config.rs; done",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "deny-bash-heredoc-redirect-into-a-crate-source",
            "cat > crates/er-title-flow/src/lib.rs <<'EOF'\npub fn x() {}\nEOF",
            False,
            "no Frida measurement behind it",
        ),
        # A checkout from another ref writes content head does not hold; one back to head (or to an
        # index matching head) only undoes uncommitted changes and is admitted by the reader's
        # `REVERT-TO-HEAD bash command=` verdict.
        PolicyCase(
            "deny-bash-git-checkout-of-a-crate-source-from-another-ref",
            "git checkout main -- crates/er-title-flow/src/lib.rs",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "deny-bash-git-restore-of-a-crate-source-from-an-older-commit",
            "git restore --source=HEAD~1 crates/er-title-flow/src/lib.rs",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "allow-bash-git-checkout-of-a-crate-source-back-to-head",
            "git checkout -- crates/er-title-flow/src/lib.rs",
            True,
        ),
        PolicyCase(
            "allow-bash-git-restore-of-a-crate-source-back-to-head",
            "git restore --staged --worktree crates/er-title-flow/src/lib.rs",
            True,
        ),
        PolicyCase(
            "allow-write-of-a-crate-source-with-its-head-content",
            "",
            True,
            extra_tool_input={
                "file_path": str(REPO_ROOT / "crates/er-title-flow/src/lib.rs"),
                "content": REVERT_HEAD_CONTENT,
            },
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "deny-write-of-a-crate-source-adding-a-line-head-lacks",
            "",
            False,
            "no Frida measurement behind it",
            extra_tool_input={
                "file_path": str(REPO_ROOT / "crates/er-title-flow/src/lib.rs"),
                "content": REVERT_HEAD_CONTENT + "pub const NOT_IN_HEAD: u32 = 1;\n",
            },
            include_timeout=False,
            tool_name="Write",
        ),
        PolicyCase(
            "allow-bash-read-of-a-crate-source",
            "sed -n '1,40p' crates/er-title-flow/src/lib.rs",
            True,
        ),
        PolicyCase(
            "allow-bash-diff-of-a-crate-source",
            "git diff crates/er-title-flow/src/lib.rs",
            True,
        ),
        PolicyCase(
            "allow-bash-write-of-a-non-rust-file-under-crates",
            "cat > crates/er-title-flow/Cargo.toml <<'EOF'\n[package]\nEOF",
            True,
        ),
        # The escape an agent walked through: `sed -i` on crate sources from inside a
        # `while ... eval ...` loop, allowed while an Edit of the same crate was refused.
        PolicyCase(
            "deny-bash-while-eval-sed-loop-over-crate-sources",
            "ls crates/er-quickload/src/*.rs | while read f; do eval \"sed -i 's/a/b/' $f\"; done",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "deny-bash-while-eval-sed-loop-naming-no-crate",
            "while read f; do eval \"sed -i 's/a/b/' $f\"; done < /tmp/list",
            False,
            "whether or not the command names a crate",
        ),
        PolicyCase(
            "deny-bash-plain-sed-in-place-on-a-crate-file",
            "sed -i 's/a/b/' crates/er-quickload/src/lib.rs",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "allow-bash-sed-read-of-a-crate-file",
            "sed -n '1,5p' crates/er-quickload/src/lib.rs",
            True,
        ),
        PolicyCase("allow-bash-cargo-test-of-a-crate", "cargo test -p er-quickload", True),
        PolicyCase(
            "allow-bash-sed-in-place-outside-crates",
            "sed -i 's/a/b/' scripts/cupcake-sed-fixture.py",
            True,
        ),
    ])

    # --- an edit that changes only Rust comments ---------------------------------------------
    #
    # The real reader lexes `COMMENTED_RUST` before and after; the Frida log is absent, so only a
    # comment-only verdict opens the gate. The Bash cases are the `sed -i` a subagent was refused
    # for on 2026-12-05, rewording a script name inside a `//!` comment.
    comment_sed = (
        f"sed -i 's|scan-struct-field-access.py|x86-disp-scan.py|' {COMMENTED_RUST}"
    )
    cases.extend([
        PolicyCase("allow-bash-sed-of-a-comment-in-a-crate-source", comment_sed, True),
        PolicyCase(
            "deny-bash-sed-of-code-in-a-crate-source",
            f"sed -i 's/fn f()/fn g()/' {COMMENTED_RUST}",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "deny-bash-sed-of-a-string-literal-that-looks-like-a-comment",
            f"sed -i 's|http://x|http://y|' {COMMENTED_RUST}",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "deny-bash-comment-sed-chained-to-another-command",
            f"{comment_sed} && sed -n 1p {COMMENTED_RUST}",
            False,
            "no Frida measurement behind it",
        ),
        PolicyCase(
            "allow-edit-of-a-comment-in-a-crate-source",
            "",
            True,
            extra_tool_input={
                "file_path": str(COMMENTED_RUST),
                "old_string": "scan-struct-field-access.py",
                "new_string": "x86-disp-scan.py",
            },
            include_timeout=False,
            tool_name="Edit",
        ),
        PolicyCase(
            "deny-edit-of-a-string-literal-that-looks-like-a-comment",
            "",
            False,
            "no Frida measurement behind it",
            extra_tool_input={
                "file_path": str(COMMENTED_RUST),
                "old_string": '"http://x"',
                "new_string": '"http://y"',
            },
            include_timeout=False,
            tool_name="Edit",
        ),
    ])

    # --- an edit that only deletes items nothing references -----------------------------------
    #
    # The real reader judges `DEAD_RUST` and searches the tracked tree; the Frida log is absent, so
    # only a dead-code verdict opens the gate, and a refusal names why.
    def dead_edit(name: str, old: str, new: str, allowed: bool, reason: str = "") -> PolicyCase:
        return PolicyCase(
            name,
            "",
            allowed,
            reason,
            extra_tool_input={"file_path": str(DEAD_RUST), "old_string": old, "new_string": new},
            include_timeout=False,
            tool_name="Edit",
        )

    cases.extend([
        dead_edit("allow-edit-deleting-an-unreferenced-const", DEAD_ITEM, "", True),
        dead_edit(
            "deny-edit-deleting-a-const-still-referenced",
            "pub const READ: u32 = 2;\n",
            "",
            False,
            "`READ` is still referenced",
        ),
        dead_edit(
            "deny-edit-deleting-an-unreferenced-const-and-adding-a-line",
            DEAD_ITEM,
            "pub const OTHER: u32 = 0x10;\n",
            False,
            "adds or changes a non-blank line",
        ),
        dead_edit(
            "deny-edit-deleting-a-statement-from-a-test-fn-body",
            DEAD_STATEMENT,
            "",
            False,
            "not whole items",
        ),
        dead_edit("allow-edit-narrowing-an-import-to-the-name-still-used", DEAD_IMPORT, DEAD_IMPORT_NARROWED, True),
        dead_edit(
            "deny-edit-adding-a-name-to-an-import",
            DEAD_IMPORT,
            "use std::{fmt, path::Path, sync::atomic::Ordering};\n",
            False,
            "adds or changes an import",
        ),
    ])

    # --- resolving a conflict of a stopped merge --------------------------------------------
    #
    # Removing conflict markers from a crate file during a stopped rebase. The real signal runs
    # against a real stopped merge with the Frida log absent, so only the conflict opens the gate.
    cases.extend([
        PolicyCase(
            "allow-edit-resolving-a-conflicted-crate-source",
            "",
            True,
            extra_tool_input={
                "file_path": str(CONFLICTED_RUST),
                "old_string": "<<<<<<< HEAD\npub const A: u32 = 2;\n=======\n",
                "new_string": "pub const A: u32 = 2;\n",
            },
            include_timeout=False,
            tool_name="Edit",
        ),
        PolicyCase(
            "deny-edit-of-an-unconflicted-crate-source-during-the-same-merge",
            "",
            False,
            "no Frida measurement behind it",
            extra_tool_input={
                "file_path": str(CLEAN_RUST_IN_CONFLICTED_REPO),
                "old_string": "mod addr;\n",
                "new_string": "mod addr;\nmod extra;\n",
            },
            include_timeout=False,
            tool_name="Edit",
        ),
        # gh_pr_title_conventional: the PR title is the `--title` of the `gh pr create` inside the
        # quoted argument, not the kitty helper's own `--title`. The deny side uses `gh pr edit`
        # because the machine-global attribution guard refuses a body-less `gh pr create` first.
        PolicyCase(
            "allow-kitty-handoff-of-a-typed-pr-title",
            "cd /home/banon/projects/er-mods-rs/.worktrees/pr-kitty-tabs && python3 "
            "scripts/kitty-user-command.py --title 'push python-write guard fix' --why 'The agent "
            "may not push. ...' -- 'git -C /home/banon/projects/er-mods-rs push -u origin fix/x && "
            "gh pr create -R Banon-Labs/er-mods-rs --draft --base main --head fix/x --title "
            "\"fix(cupcake): admit committed scripts in .worktrees checkouts; close six "
            "scratch-script escapes\" --body-file /tmp/pr.md'",
            True,
        ),
        PolicyCase(
            "deny-kitty-handoff-of-an-untyped-pr-title",
            "cd /home/banon/projects/er-mods-rs/.worktrees/pr-kitty-tabs && python3 "
            "scripts/kitty-user-command.py --title 'push python-write guard fix' --why 'The agent "
            "may not push. ...' -- 'git -C /home/banon/projects/er-mods-rs push -u origin fix/x && "
            "gh pr create -R Banon-Labs/er-mods-rs --draft --base main --head fix/x --title "
            "\"push it\" --body-file /tmp/pr.md'",
            False,
            "title : push it",
        ),
        PolicyCase(
            "deny-gh-pr-edit-with-an-untyped-title",
            'gh pr edit 421 --title "bad"',
            False,
            "title : bad",
        ),
        # The verdict is CI's checker, run by the `pr_title_check` signal: a well-typed title over
        # its 100-character limit (CI refused one of 128) is denied with the checker's words.
        PolicyCase(
            "deny-gh-pr-edit-with-a-title-over-the-checker-length-limit",
            "gh pr edit 421 --title \"fix(check): the frida evidence wiring test waits on events, "
            "not a yield count, and the suite's children are judged, not cut down\"",
            False,
            "problem : subject is 128 characters; the limit is 100",
        ),
        PolicyCase(
            "deny-gh-pr-edit-with-an-over-long-short-flag-title",
            "gh pr edit 421 -t 'feat: " + "x" * 100 + "'",
            False,
            "[conventional-commit-subject] REFUSED -- this subject",
        ),
        PolicyCase(
            "deny-gh-pr-edit-with-an-over-long-equals-form-title",
            'gh pr edit 421 --title="feat: ' + "x" * 100 + '"',
            False,
            "the limit is 100",
        ),
        # The checker exempts a git-authored `Merge ...` subject, so the guard does too.
        PolicyCase(
            "allow-gh-pr-edit-with-a-title-the-checker-exempts",
            "gh pr edit 421 --title \"Merge branch 'main' into feature\"",
            True,
        ),
        # The title after a heredoc whose body holds an apostrophe, as the engine delivers it: the
        # signal and the policy must read the same title for the verdict to apply.
        PolicyCase(
            "deny-gh-pr-edit-over-long-title-after-a-heredoc-with-an-apostrophe",
            "cat > /tmp/x.md <<'EOF'\nThe shader didn't start off (it was `on`).\nEOF\n"
            "gh pr edit 421 --title 'fix(er-cel-shade): " + "y" * 90 + "'",
            False,
            "the limit is 100",
        ),
        PolicyCase(
            "allow-gh-pr-edit-typed-title-after-a-heredoc-with-an-apostrophe",
            "cat > /tmp/x.md <<'EOF'\nThe shader didn't start off (it was `on`).\nEOF\n"
            "gh pr edit 421 --title 'fix(er-cel-shade): start with cel shading off'",
            True,
        ),
        # no_gh_pr_merge_loop: a `gh pr merge` a shell loop retries never exits, so the task
        # notification never fires; one merge, or one chained with its cleanup, is not a loop.
        PolicyCase(
            "deny-gh-pr-merge-retried-in-a-while-loop",
            "while true; do for pr in 801 802; do gh pr merge $pr --merge || echo 'merge refused, "
            "retrying'; done; sleep 60; done",
            False,
            "scripts/merge-when-ready.py",
        ),
        PolicyCase(
            "deny-gh-pr-merge-loop-inside-bash-c",
            "bash -c 'until gh pr merge 5 --merge; do sleep 60; done'",
            False,
            "blocked `gh pr merge` inside a shell loop",
        ),
        PolicyCase(
            "allow-gh-pr-merge-after-a-wait-loop",
            "until gh pr checks 5; do sleep 30; done; gh pr merge 5 --merge",
            True,
        ),
        PolicyCase(
            "allow-gh-pr-merge-chained-with-its-cleanup",
            "gh pr merge 5 --merge && python3 scripts/after-merge-cleanup.py 5",
            True,
        ),
        PolicyCase(
            "allow-merge-when-ready-script",
            "python3 scripts/merge-when-ready.py 801 802 --repo Banon-Labs/er-mods-rs",
            True,
        ),
        # no_work_on_stale_main: work-starting calls are refused while local `main` is behind
        # origin's, with the fast-forward command named; the sync itself and reads are not.
        PolicyCase(
            "deny-edit-while-main-is-behind",
            "",
            False,
            "pull --ff-only origin main",
            {"file_path": str(REPO_ROOT / "AGENTS.md"), "old_string": "a", "new_string": "b"},
            include_timeout=False,
            tool_name="Edit",
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "behind"),),
        ),
        PolicyCase(
            "deny-write-while-main-is-behind",
            "",
            False,
            "is behind origin's `main`",
            {"file_path": str(REPO_ROOT / "docs" / "stale-main-case.md"), "content": "x\n"},
            include_timeout=False,
            tool_name="Write",
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "behind"),),
        ),
        PolicyCase(
            "deny-agent-launch-while-main-is-behind",
            "",
            False,
            "Agent launch",
            {"description": "x", "prompt": "x"},
            include_timeout=False,
            tool_name="Agent",
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "behind"),),
        ),
        PolicyCase(
            "deny-worktree-add-while-main-is-behind",
            "git worktree add .worktrees/stale-main-case -b fix/stale-main-case",
            False,
            "pull --ff-only origin main",
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "behind"),),
        ),
        PolicyCase(
            "deny-switch-create-while-main-has-diverged",
            "git switch -c fix/stale-main-case",
            False,
            "has diverged",
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "diverged"),),
        ),
        PolicyCase(
            "allow-the-sync-while-main-is-behind",
            "git -C /home/banon/projects/er-mods-rs pull --ff-only origin main",
            True,
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "behind"),),
            absent_text="is behind origin's `main`",
        ),
        PolicyCase(
            "allow-ref-only-sync-while-main-is-behind",
            "git fetch origin main:main",
            True,
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "behind"),),
            absent_text="is behind origin's `main`",
        ),
        PolicyCase(
            "allow-git-status-while-main-is-behind",
            "git status --short",
            True,
            extra_env=(("CUPCAKE_MAIN_SYNC_OVERRIDE", "behind"),),
        ),
        PolicyCase(
            "allow-worktree-add-while-main-is-current",
            "git worktree add .worktrees/stale-main-case -b fix/stale-main-case",
            True,
            absent_text="is behind origin's `main`",
        ),
        # The edit itself is the evidence here: no stopped operation, no Frida log, and the
        # verdict path above cannot answer. The pair differs by one line found on neither side.
        PolicyCase(
            "allow-edit-resolving-a-conflict-from-its-own-sides",
            "",
            True,
            extra_tool_input={
                "file_path": str(ADDR_RS),
                "old_string": ADDR_RS_CONFLICT,
                "new_string": ADDR_RS_RESOLUTION,
            },
            include_timeout=False,
            tool_name="Edit",
        ),
        PolicyCase(
            "deny-edit-resolving-a-conflict-with-a-line-on-neither-side",
            "",
            False,
            "replaces a git conflict block",
            extra_tool_input={
                "file_path": str(ADDR_RS),
                "old_string": ADDR_RS_CONFLICT,
                "new_string": ADDR_RS_RESOLUTION + "\npub(crate) const GET_SPAWN_POS_FALLBACK: u32 = 0x004b_c500;",
            },
            include_timeout=False,
            tool_name="Edit",
        ),
    ])

    # --- a TaskStop on a subagent still waiting on its own background work -----------
    #
    # Each case hands the real signal a fixture transcript without the TaskStop's own line, as in
    # the main session while hooks run.
    taskstop_fixtures = REPO_ROOT / ".cupcake" / "tests" / "fixtures"
    for name, fixture, allow, text in (
        ("deny-taskstop-on-agent-waiting-on-its-own-background-work", "taskstop_waiting_agent.jsonl",
         False, "is waiting on its own background work"),
        ("allow-taskstop-on-waiting-agent-the-user-said-to-stop", "taskstop_waiting_agent_user_says_stop.jsonl",
         True, None),
        ("allow-taskstop-on-agent-that-finished", "taskstop_finished_agent.jsonl", True, None),
    ):
        cases.append(PolicyCase(
            name, "", allow, text,
            extra_tool_input={"task_id": "abce87a3bda959d98"},
            extra_event={"transcript_path": str(taskstop_fixtures / fixture),
                         "tool_use_id": f"toolu_regression_{name}"},
            include_timeout=False,
            tool_name="TaskStop",
        ))

    # --- a TaskStop answering a question about a subagent and its shell --------------
    #
    # The shell's launch is acknowledged only in `<fixture>/subagents/agent-a21ecbf56f657ca3d.jsonl`;
    # bmon1 is the main session's own Monitor.
    for name, fixture, task, allow, text in (
        ("deny-taskstop-on-agent-the-user-asked-a-question-about", "taskstop_question_incident.jsonl",
         "a21ecbf56f657ca3d", False, "Answer the question and stop there"),
        ("deny-taskstop-on-subagent-shell-the-user-asked-a-question-about",
         "taskstop_question_incident.jsonl", "bguy2od6u", False, "started by subagent a21ecbf56f657ca3d"),
        ("allow-taskstop-on-own-monitor-while-the-user-asks-a-question", "taskstop_question_incident.jsonl",
         "bmon1", True, None),
        ("allow-taskstop-on-agent-after-stop-the-subagent", "taskstop_question_user_says_stop_subagent.jsonl",
         "a21ecbf56f657ca3d", True, None),
        ("allow-taskstop-on-subagent-shell-after-kill-it-by-id", "taskstop_question_user_says_kill_shell.jsonl",
         "bguy2od6u", True, None),
        ("deny-taskstop-on-subagent-shell-after-is-that-shell-needed",
         "taskstop_question_user_asks_shell_needed.jsonl", "bguy2od6u", False, "asks a question"),
    ):
        cases.append(PolicyCase(
            name, "", allow, text,
            extra_tool_input={"task_id": task},
            extra_event={"transcript_path": str(taskstop_fixtures / fixture),
                         "tool_use_id": f"toolu_regression_{name}"},
            include_timeout=False,
            tool_name="TaskStop",
        ))

    # --- a Monitor armed by a subagent ---------------------------------------------------
    #
    # `agent_id` reaches the policy only through the `subagent_id` signal, so these run it.
    throttled_monitor = {"command": "tail -F /x/run.log | python3 scripts/monitor-throttle.py 10",
                         "description": "regression case"}
    for name, event, allow, text in (
        ("deny-monitor-armed-by-a-subagent", {"agent_id": "a8748dea441b1674d"}, False,
         "Monitor in a subagent"),
        ("allow-throttled-monitor-in-the-main-session", {}, True, None),
    ):
        cases.append(PolicyCase(
            name, "", allow, text,
            extra_tool_input=throttled_monitor,
            extra_event=event or None,
            include_timeout=False,
            tool_name="Monitor",
        ))

    # --- a write that leaves the engine's policy set uncompiled ------------------------
    #
    # The probe path is never written: the eval only judges the Write, against a copy of .cupcake.
    probe = REPO_ROOT / ".cupcake" / "policies" / "claude" / "zz_policy_regression_compile_probe.rego"
    probe_head = ("# METADATA\n# scope: package\n# custom:\n#   routing:\n"
                  "#     required_events: [\"PreToolUse\"]\n#     required_tools: [\"Bash\"]\n"
                  "package cupcake.policies.claude.zz_policy_regression_compile_probe\n\nimport rego.v1\n\n")
    for name, path, body, allow, text in (
        ("deny-write-of-a-policy-calling-an-undefined-function", probe,
         'deny contains value_of("x") if input.hook_event_name == "PreToolUse"\n', False,
         "undefined function value_of"),
        ("allow-write-of-a-policy-that-compiles", probe,
         'deny contains value_of("x") if input.hook_event_name == "PreToolUse"\n\n'
         'value_of(name) := name\n', True, None),
        ("allow-write-of-a-broken-rego-under-tests", REPO_ROOT / ".cupcake" / "tests" / "zz_probe_test.rego",
         'deny contains value_of("x") if input.hook_event_name == "PreToolUse"\n', True, None),
    ):
        cases.append(PolicyCase(
            name, "", allow, text,
            extra_tool_input={"file_path": str(path), "content": probe_head + body},
            include_timeout=False,
            tool_name="Write",
        ))

    # --- a forced worktree removal over files nobody looked at -------------------------
    #
    # 2026-12-03: `git worktree remove --force .worktrees/roar-build` after a check of tracked
    # changes only. The signal runs for real against the fixture repository built above.
    wt = WT_REMOVE_FIXTURE
    for name, command, allow, text in (
        ("deny-force-remove-of-worktree-with-untracked-file",
         f"git worktree remove --force {wt['untracked']}", False, "?? run-output.json"),
        ("deny-force-remove-of-worktree-with-modified-file-under-git-dash-c",
         f"git -C {wt['repo']} worktree remove -f {wt['modified']}", False, "M tracked.txt"),
        ("deny-force-remove-of-worktree-with-target-output-after-cd",
         f"cd {wt['repo']} && git status --short; git worktree remove -f ../wt/target-output",
         False, "target/roar-build/ranking.json (ignored)"),
        ("allow-force-remove-of-clean-worktree", f"git worktree remove --force {wt['clean']}", True, None),
        ("allow-force-remove-of-worktree-with-only-cargo-target",
         f"git worktree remove --force {wt['cargo-only']}", True, None),
        ("allow-force-remove-of-missing-path",
         f"git worktree remove --force {_WT_REMOVE_DIR / 'nowhere'}", True, None),
        ("allow-unforced-remove-of-dirty-worktree", f"git worktree remove {wt['untracked']}", True, None),
    ):
        cases.append(PolicyCase(name, command, allow, text))

    # --- the same gate's one Rust exemption: an edit that only moves a `cfg` line ----------
    #
    # Neither instrument the gate accepts can measure which items a feature set compiles, so a
    # `dead_code` repair used to need a game launch to license an attribute. The carve-out is
    # decided from the Edit's own `old_string`/`new_string`, and its opa suite proves the
    # comparison; these two prove it survives cupcake's WASM runtime, which is the half this
    # policy has already watched go inert once.
    #
    # The allow case is the load-bearing one and it depends on no verdict at all -- that is the
    # point of the carve-out. The deny case rests on the same assumption as the Bash denials
    # above: a commit spends the measurement, so an unproven verdict is the normal state of a
    # checkout.
    gated_constant = (
        "pub(crate) const TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA: usize =\n"
        "    er_game_base::rva::TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA;"
    )
    gated_file = REPO_ROOT / "crates" / "er-quickload" / "src" / "constants" / "stats_panel_background.rs"
    cases.extend([
        PolicyCase(
            "allow-edit-that-only-adds-a-feature-gate",
            "",
            True,
            extra_tool_input={
                "file_path": str(gated_file),
                "old_string": gated_constant,
                "new_string": '#[cfg(feature = "quit-rows")]\n' + gated_constant,
            },
            include_timeout=False,
            tool_name="Edit",
        ),
        PolicyCase(
            "deny-edit-that-carries-a-body-change-beside-a-feature-gate",
            "",
            False,
            "no Frida measurement behind it",
            extra_tool_input={
                "file_path": str(gated_file),
                "old_string": gated_constant,
                "new_string": (
                    '#[cfg(feature = "quit-rows")]\n'
                    "pub(crate) const TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA: usize = 0x74b140;"
                ),
            },
            include_timeout=False,
            tool_name="Edit",
        ),
    ])

    # The GitHub attribution guard is machine-global (XDG config, Banon-Labs/cupcake-config), not
    # repo-local, so CI checkouts do not have it and a footerless gh body is (correctly) allowed
    # there. Exercise its heredoc-substitution fallback only where that policy is installed.
    attribution_policy = (
        Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
        / "cupcake"
        / "policies"
        / "claude"
        / "github_attribution_guard.rego"
    )
    if attribution_policy.is_file():
        cases.extend(
            [
                # gh_context cannot expand --body "$(cat <<'EOF'...)" and matches the raw text.
                PolicyCase(
                    "allow-gh-pr-edit-heredoc-substitution-body-with-footer",
                    'gh pr edit 19 --repo Banon-Labs/er-mods-rs --body "$(cat <<\'EOF\'\n'
                    "## What changed\n\nA thing.\n\n"
                    "## Why\n\nBecause.\n\n"
                    "## Evidence\n\nNot proven: nothing was run.\n\n"
                    "\U0001f916 Written by Claude Fable 5, authorized by @chozandrias76\n"
                    'EOF\n)"',
                    True,
                ),
                # ... and the same form without the footer must still deny (the raw
                # command fallback must not weaken the guard).
                PolicyCase(
                    "deny-gh-pr-edit-heredoc-substitution-body-without-footer",
                    # Template-complete, so only the footer is missing.
                    'gh pr edit 19 --repo Banon-Labs/er-mods-rs --body "$(cat <<\'EOF\'\n'
                    "## What changed\n\nA thing.\n\n"
                    "## Why\n\nBecause.\n\n"
                    "## Evidence\n\nNot proven: nothing was run.\n"
                    'EOF\n)"',
                    False,
                    "attribution footer",
                ),
            ]
        )
    else:
        print(f"skip: gh-attribution guard cases (no global policy at {attribution_policy})")
    width = pool_width(len(cases), _permitted_cores(), _load_average(), os.cpu_count(),
                       os.environ.get("CUPCAKE_POLICY_TEST_JOBS"))
    print(f"cupcake policy cases: {len(cases)} on {width} worker(s)", flush=True)
    failures = run_cases(cases, run_case, width)
    events = _OPA_BUILD_CACHE_DIR / "events"
    if events.is_file():
        tally = events.read_text(encoding="utf-8").split()
        print(f"opa build cache: {tally.count('miss')} compile(s), {tally.count('hit')} reuse(s)")
    if failures:
        raise AssertionError(f"{len(failures)} policy case(s) failed:\n\n" + "\n\n".join(sorted(failures)))
    print("cupcake policy regression tests passed")
    return 0


# Measured 2026-08-31, 16 cores at loadavg ~100: 8 workers 26.5s, 12 20.4s, 16 21.8s, 24 21.6s.
POOL_WIDTH_CEILING = 12
# loadavg is a minute-old average, and a cached eval (~0.4s) is far from the per-eval timeout at
# width 4. Measured 2026-10-20 with 14 of 16 cores busy: width 4 passed with no retries.
POOL_WIDTH_FLOOR = 4


def _permitted_cores() -> int | None:
    """The affinity mask, which is what scripts/lib/cpu-courtesy.sh narrows for a gate run."""
    try:
        return len(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        return None


def _load_average() -> float | None:
    try:
        return os.getloadavg()[0]
    except (AttributeError, OSError):
        return None


def pool_width(n_cases: int, permitted: int | None, load1: float | None, machine_cores: int | None,
               override: str | None = None) -> int:
    """How many evals to run at once: the cores that are actually free, not the cores that exist.

    The width used to be `min(12, affinity)`. On 2026-10-20 that put 8 concurrent evals onto a
    machine where the pre-push hook was running ten stages in parallel and another session's full
    check.sh was running too, and a case timed out. Each eval is a multi-threaded process (opa
    build was ~2 CPU-seconds of it before the compile cache), so a pool sized to the mask
    oversubscribes a machine whose other users already hold the mask. The free share is the
    machine's cores minus its one-minute load, capped by the mask, the ceiling above and the case
    count. `CUPCAKE_POLICY_TEST_JOBS` overrides outright.
    """
    if override and override.strip().isdigit() and int(override) > 0:
        return min(int(override), max(1, n_cases))
    width = POOL_WIDTH_CEILING
    if permitted:
        width = min(width, permitted)
    if load1 is not None and machine_cores:
        width = min(width, max(POOL_WIDTH_FLOOR, int(machine_cores - load1)))
    return max(1, min(width, n_cases))


# How many times a case with no verdict is run again after the pool, one at a time.
RETRY_ATTEMPTS = 3


def run_cases(cases: Sequence[PolicyCase], runner: Callable[[PolicyCase], None], width: int,
              log: Callable[[str], None] = lambda line: print(line, file=sys.stderr, flush=True)) -> list[str]:
    """Run every case on the pool, re-run each one that gave no verdict on its own, return the
    failures.

    A case's eval is already judged when its window expires (scripts/starved_or_hung.py): one
    that is runnable but starved of CPU is waited on, and only one that is asleep, spinning, or
    starved past its windows reaches here. A case whose eval answered wrongly after a signal ran out
    of time (CaseNoVerdict) reaches here too. Each gets up to RETRY_ATTEMPTS more attempts after the
    pool has drained, one at a time, with nothing of this suite competing with it -- which says
    nothing about the rest of the machine, so the failure carries the last attempt's own reading
    (hung, spinning, starved, or the signal that ran out of time) rather than calling every second
    timeout a hang. A hung or spinning reading is not load and is not tried again. A signal that ran
    out of time on every attempt is run on its own (`signal_cost`), which says whether its CPU cost
    fits its timeout (starved) or not (a regression). A wrong verdict with every signal answered
    fails at once: that is a real one.

    Every failing case is reported, not only the first to finish: a rule change that moves several
    verdicts at once should be read as one list.
    """
    failures: list[str] = []
    timed_out: list[tuple[PolicyCase, str]] = []
    with ThreadPoolExecutor(max_workers=max(1, width)) as pool:
        futures = {pool.submit(runner, case): case for case in cases}
        for future in as_completed(futures):
            try:
                future.result()
            except CaseTimedOut as exc:
                timed_out.append((futures[future], str(exc)))
            except AssertionError as exc:
                failures.append(str(exc))
    for case, reading in sorted(timed_out, key=lambda pair: pair[0].name):
        last: CaseTimedOut | None = None
        for attempt in range(1, RETRY_ATTEMPTS + 1):
            log(f"retry: {case.name} gave no verdict ({reading}); attempt {attempt} of "
                f"{RETRY_ATTEMPTS} with no other case of this suite running")
            try:
                runner(case)
            except CaseTimedOut as exc:
                last, reading = exc, str(exc)
                if reading.startswith(("hung:", "spinning:")):
                    break
                continue
            except AssertionError as exc:
                failures.append(str(exc))
            else:
                log(f"retry: {case.name} passed on its own")
            last = None
            break
        if last is None:
            continue
        detail = str(last)
        if isinstance(last, CaseNoVerdict) and last.event is not None:
            detail += "".join(f"; {signal_cost(name, last.event, last.env or {})}" for name in last.signals)
        failures.append(f"{case.name}: no verdict in the pool or in {attempt} attempt(s) after it with "
                        f"no other case of this suite running -- {detail}")
    return failures


def selftest() -> int:
    """The pool sizing, the timeout retry and the compile cache, without one real policy case."""
    problems: list[str] = []

    def expect(label: str, got: object, want: object) -> None:
        if got != want:
            problems.append(f"{label}: got {got!r}, want {want!r}")

    expect("idle 16-core box", pool_width(176, 16, 0.5, 16), 12)
    expect("courtesy mask of 8", pool_width(176, 8, 0.5, 16), 8)
    expect("half the machine busy", pool_width(176, 16, 10.0, 16), 6)
    expect("2026-10-20 pre-push load", pool_width(176, 8, 36.6, 16), POOL_WIDTH_FLOOR)
    expect("no loadavg", pool_width(176, 8, None, 16), 8)
    expect("no affinity", pool_width(176, None, 2.0, 16), 12)
    expect("fewer cases than cores", pool_width(3, 16, 0.0, 16), 3)
    expect("override", pool_width(176, 8, 36.6, 16, "5"), 5)
    expect("junk override ignored", pool_width(176, 8, 0.0, 16, "lots"), 8)

    # Retry: a case with no verdict is run again, up to RETRY_ATTEMPTS times, and passes once it
    # answers rightly; a hung one is tried once more and no further; a wrong verdict with every
    # signal answered is not retried.
    attempts: dict[str, int] = {}

    def fake_runner(case: PolicyCase) -> None:
        attempts[case.name] = attempts.get(case.name, 0) + 1
        if case.name == "flaky" and attempts[case.name] == 1:
            raise CaseTimedOut("starved: 0.2s of CPU in 30s")
        if case.name == "hang":
            raise CaseTimedOut("hung: 0.0s of CPU in 30s, a thread runnable in 0 of 5 samples")
        if case.name == "starved":
            raise CaseTimedOut("starved: runnable but starved for 8 windows of 30s")
        # The failed pre-push's `allow-git-c-commit-*-from-main-session` cases: a deny because
        # worktree_branches ran out of time, here three times, then the allow they should give.
        if case.name == "signal-starved" and attempts[case.name] <= 3:
            raise CaseNoVerdict("no verdict: signal worktree_branches timed out inside cupcake")
        if case.name == "signal-always":
            raise CaseNoVerdict("no verdict: signal rego_compile_check answered unchecked (the check timed out)")
        if case.name == "wrong":
            raise AssertionError("wrong: expected allow=True")

    logged: list[str] = []
    fake_cases = [PolicyCase(n, "true", True)
                  for n in ("ok", "flaky", "hang", "starved", "signal-starved", "signal-always", "wrong")]
    failures = run_cases(fake_cases, fake_runner, 4, logged.append)
    expect("attempts", attempts, {"ok": 1, "flaky": 2, "hang": 2, "starved": 1 + RETRY_ATTEMPTS,
                                  "signal-starved": 4, "signal-always": 1 + RETRY_ATTEMPTS, "wrong": 1})
    expect("failures", sorted(f.split(":")[0] for f in failures), ["hang", "signal-always", "starved", "wrong"])
    expect("hang named as a hang", any("-- hung:" in f for f in failures if f.startswith("hang")), True)
    # The failed pre-push called a second timeout "a hang, not load" whatever the machine was
    # doing. A case starved on every attempt is reported as starved.
    expect("starved named as starved, not a hang",
           [("-- starved:" in f, "hung" in f) for f in failures if f.startswith("starved")], [(True, False)])
    expect("a signal out of time on every attempt names the signal",
           any("rego_compile_check answered unchecked" in f for f in failures if f.startswith("signal-always")),
           True)
    expect("no failure claims 'a hang, not load'", any("a hang, not load" in f for f in failures), False)
    expect("retry logged", sum("retry: flaky" in line for line in logged), 2)
    expect("retry of a real hang logged with its reading",
           any("retry: hang gave no verdict (hung:" in line for line in logged), True)

    # The no-verdict reading, on the two shapes the failed pre-pushes printed.
    dropped_out = ("{\"hookSpecificOutput\":{}}\n\x1b[31mERROR\x1b[0m Signal 'worktree_branches' failed: "
                   "Signal execution timed out\n")
    with tempfile.TemporaryDirectory(prefix="no-verdict-selftest-") as tmp:
        empty = Path(tmp) / "empty"
        empty.mkdir()
        got = no_verdict_reading(dropped_out, empty)
        expect("a dropped signal is no verdict",
               (got is not None and "signal worktree_branches timed out inside cupcake" in got[0],
                got[1] if got else None), (True, ("worktree_branches",)))
        expect("every signal answered is a verdict", no_verdict_reading("{}\n", empty), None)
        traced = Path(tmp) / "traced"
        traced.mkdir()
        (traced / "trace.txt").write_text(
            "  - rego_compile_check: ./.cupcake/signals/rego_compile_check.sh (4790ms)\n"
            "    → \"REGOCHECK\\tunchecked\\t/r/.cupcake/policies/claude/p.rego\\nthe check timed out\"\n"
            "  - other: ./.cupcake/signals/other.sh (3ms)\n    → \"REGOCHECK\\tunchecked\\t/r/p.rego\\n"
            "cupcake or opa is not on PATH\"\n", encoding="utf-8")
        got = no_verdict_reading("{}\n", traced)
        expect("an unchecked that ran out of time is no verdict, one that could not run is not",
               got[0].split(",")[0] if got else None,
               "signal rego_compile_check answered unchecked (the check timed out)")
    expect("a registered signal's timeout", signal_timeout_seconds("worktree_branches"), 3.0)
    expect("a discovered signal's timeout", signal_timeout_seconds("rego_compile_check"),
           DISCOVERED_SIGNAL_TIMEOUT_SECONDS)
    cost = signal_cost("worktree_branches", {"tool_input": {"command": "true"}},
                       {**os.environ, "CUPCAKE_WORKTREE_BRANCHES_OVERRIDE": "worktree /x\n"})
    expect("a cheap signal run on its own reads as starved", "starved, not a regression" in cost, True)

    # The judge behind CaseTimedOut, on numbers and on real children (scripts/starved_or_hung.py).
    problems.extend(starved_or_hung.selftest())

    # The compile cache, against a fake `opa` that counts its compiles. Same tree in two different
    # directories hits; one changed byte misses; a non-build call passes straight through.
    with tempfile.TemporaryDirectory(prefix="opa-build-cache-selftest-") as tmp:
        root = Path(tmp)
        counter = root / "compiles"
        fake_opa = root / "opa"
        fake_opa.write_text(
            "#!/usr/bin/env bash\n"
            f"echo x >> {counter}\n"
            'if [ "$1" = build ]; then out=""; prev=""; for a in "$@"; do\n'
            '  [ "$prev" = -o ] && out="$a"; prev="$a"; done\n'
            '  cat "${@: -3:1}"/*.rego > "$out"; else echo passthrough; fi\n',
            encoding="utf-8")
        fake_opa.chmod(0o755)
        cache = root / "cache"
        env = {**os.environ, "ER_OPA_REAL": str(fake_opa), "ER_OPA_BUILD_CACHE": str(cache)}

        def build(tag: str, content: str) -> str:
            d = root / tag
            d.mkdir()
            (d / "p.rego").write_text(content, encoding="utf-8")
            starved_or_hung.run(["bash", str(OPA_BUILD_CACHE_SHIM), "build", "-t", "wasm", "-e", "x", str(d),
                                 "-o", str(d / "bundle.tar.gz")], env=env, check=True, window=10)
            return (d / "bundle.tar.gz").read_text(encoding="utf-8")

        def compiles() -> int:
            return len(counter.read_text(encoding="utf-8").split()) if counter.exists() else 0

        expect("first build output", build("a", "package one\n"), "package one\n")
        expect("first build compiles", compiles(), 1)
        expect("same tree elsewhere output", build("b", "package one\n"), "package one\n")
        expect("same tree elsewhere reuses", compiles(), 1)
        expect("changed tree output", build("c", "package two\n"), "package two\n")
        expect("changed tree compiles", compiles(), 2)
        passthrough = starved_or_hung.run(["bash", str(OPA_BUILD_CACHE_SHIM), "version"], env=env,
                                          text=True, window=10)
        expect("non-build passes through", passthrough.stdout.strip(), "passthrough")
        expect("events", (cache / "events").read_text(encoding="utf-8").split(), ["miss", "hit", "miss"])
    expect("argv without opa", "--opa-path" in cupcake_eval_argv(None), False)
    expect("argv with opa", cupcake_eval_argv("/usr/bin/opa")[2:4], ["--opa-path", str(OPA_BUILD_CACHE_SHIM)])

    for p in problems:
        print(f"FAIL {p}", file=sys.stderr)
    if problems:
        return 1
    print("test-cupcake-policies selftest: pool sizing, timeout retry and opa build cache ok")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        raise SystemExit(selftest())
    raise SystemExit(main())
