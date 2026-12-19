#!/usr/bin/env python3
"""Every git worktree of this repository, what is still in it, and which ones can go.

    python3 scripts/worktree-ledger.py                 # table, grouped by verdict
    python3 scripts/worktree-ledger.py --json
    python3 scripts/worktree-ledger.py --prune         # remove the `remove` ones, print what went
    python3 scripts/worktree-ledger.py --record <path> --purpose '<why it exists>'
    python3 scripts/worktree-ledger.py --context       # one line for the SessionStart hook
    python3 scripts/worktree-ledger.py --selftest

User directive 2026-12-02, verbatim: "90 older worktrees. Damn. We really really really really
really need to get in a better habit of tracking these and deleting them when we are done". The
count measured that day was 275 registered worktrees: hand-made ones under `.worktrees/`, the
Agent tool's under `.claude/worktrees/`, the pinned gate worktrees each of those grew under its own
`.worktrees/`, and a few beside the repo.

# What each worktree gets

path, branch (or detached), the files `git status` reports (tracked changes and untracked files,
ignored ones left out), the commits on `HEAD` that origin/main lacks after `git fetch origin main`
(patch-equivalent ones dropped by `git cherry`, and none at all when the branch's PR merged with
`HEAD` as its head or an ancestor of it, which covers a squash merge), the open or merged PR of the
branch (one `gh pr list --state all` call), its upstream and the commits not pushed to it, the last
activity, the processes whose cwd is inside it (`/proc/*/cwd`), and its lock.

Last activity is the newest of: the `HEAD` commit's committer time, the mtimes of the changed files,
and the mtimes of the `HEAD`, `index` and `logs/HEAD` in the worktree's admin directory (a checkout,
a commit or `git add` moves them, so a worktree made a minute ago from an old commit is not read as
old). Every `git
status` here runs with `GIT_OPTIONAL_LOCKS=0`, so the ledger never rewrites an index and never
counts its own reads as activity.

# Verdicts

    main     the main checkout. Never touched.
    pinned   a gate worktree the repo reuses for its build cache (`<checkout>/.worktrees/
             committed-compiles` or `.../pre-push-gate`; scripts/lib/pinned-worktree.sh). Never
             removed on its own; one inside a removed worktree goes with it when idle.
    active   a live process has its cwd inside, a live lock holds it, or it was touched in the
             last 24 h. A Claude Code agent lock is not live once its agent has finished
             (`agent_lock_finished`), though the session that holds it still runs.
    review   it holds uncommitted files, unmerged commits, or ignored files that are not build
             output, cache, logs or a copy (`DISPOSABLE_*`), its directory is gone, or a worktree
             inside it needs review. A person or agent decides: finish, push, or delete.
    remove   clean, nothing unmerged, no live process, idle for 24 h or more. Removing it loses
             nothing that origin/main and the main checkout do not already hold.

`--prune` removes only `remove` worktrees, deepest first, after inspecting each one again right
before it goes. It runs `git worktree remove` without `--force` (git refuses a dirty tree on its
own as well), except where git refuses a tree only because a populated submodule is inside it, which
the fresh status has already shown clean. A lock whose owner is gone (a Claude Code agent lock
naming a pid that is dead or was reused, or one whose agent the harness's records show finished)
is released first. A local branch is deleted only when it
is fully merged: `git branch -d`, or, when that refuses only because the main checkout's `HEAD` is
behind origin/main, `git update-ref -d` against the tip already shown to be in origin/main.
`main` and `master` are never deleted.

# The ledger file

`<git common dir>/worktree-ledger/records.json` holds what a path is for (`--record`), and
`inventory.json` beside it holds the last full inventory, which `--context` reads so a hook never
waits on 275 `git status` calls. A stale or missing cache starts a refresh in the background.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path

# after-merge-cleanup.py loads this file by path, so its own directory may not be on sys.path.
_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)
from cupcake_worktree_branches import worktree_records  # noqa: E402 -- the one porcelain parser
import starved_or_hung  # noqa: E402 -- beside this script in scripts/

DAY = 86400.0
#: Hard cap on every git/gh call (the repo's no-timeouts gate allows at most 30 s). A removal or
#: fetch that runs past it reports a failure for that worktree; the next --prune finishes it.
CMD_TIMEOUT_S = 30
ACTIVE_WINDOW = DAY
CONTEXT_MIN_AGE_DAYS = 7
CACHE_MAX_AGE = 6 * 3600
BASE_REF = "refs/remotes/origin/main"
PINNED_NAMES = ("committed-compiles", "pre-push-gate")
PROTECTED_BRANCHES = ("main", "master")
MAX_STAT_FILES = 400
USER_WORDS = (
    "90 older worktrees. Damn. We really really really really really need to get in a better habit "
    "of tracking these and deleting them when we are done"
)

# Variables a git hook exports that would point every command below at the wrong repository.
GIT_LOCAL_ENV = (
    "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR",
    "GIT_PREFIX", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_NAMESPACE",
)


def git_env() -> dict:
    env = {k: v for k, v in os.environ.items() if k not in GIT_LOCAL_ENV}
    env["GIT_OPTIONAL_LOCKS"] = "0"
    env["GIT_TERMINAL_PROMPT"] = "0"
    return env


def run(args: list[str], cwd: str | None = None) -> subprocess.CompletedProcess:
    # Windows of scripts/starved_or_hung.py: a git starved under the check suite's SCHED_IDLE gets
    # more; hung, spinning or stalled on the network it raises (a TimeoutExpired, caught below).
    try:
        return starved_or_hung.run(
            args, cwd=cwd, text=True, env=git_env(), window=CMD_TIMEOUT_S, errors="replace",
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        return subprocess.CompletedProcess(args, 124, "", str(exc))


def git(cwd: str, *args: str) -> subprocess.CompletedProcess:
    return run(["git", "-C", cwd, *args])


# --- worktree list ---------------------------------------------------------------------------------

@dataclass
class Registered:
    path: str
    head: str = ""
    branch: str | None = None  # short name, None when detached
    locked: str | None = None  # lock reason ("" for a lock with no reason), None when unlocked
    prunable: bool = False
    bare: bool = False


def parse_porcelain(text: str) -> list[Registered]:
    """The ledger's view of `cupcake_worktree_branches.worktree_records`, the one porcelain parser."""
    out: list[Registered] = []
    for w in worktree_records(text):
        ref = w.branch.strip() if w.branch is not None else None
        out.append(Registered(
            w.path,
            head=(w.head or "").strip(),
            branch=ref[len("refs/heads/"):] if ref is not None and ref.startswith("refs/heads/") else ref,
            locked=w.locked.strip() if w.locked is not None else None,
            prunable=w.prunable,
            bare=w.bare,
        ))
    return out


def common_dir(repo: str) -> Path:
    r = git(repo, "rev-parse", "--path-format=absolute", "--git-common-dir")
    if r.returncode != 0:
        raise SystemExit(f"worktree-ledger: {repo} is not a git checkout: {r.stderr.strip()}")
    return Path(r.stdout.strip())


def main_checkout(repo: str) -> str:
    r = git(repo, "worktree", "list", "--porcelain")
    regs = parse_porcelain(r.stdout)
    if not regs:
        raise SystemExit(f"worktree-ledger: git worktree list failed in {repo}: {r.stderr.strip()}")
    return regs[0].path


# --- processes -------------------------------------------------------------------------------------

SCRIPT_COMMS = ("python", "bash", "zsh", "sh", "fish", "dash")


def proc_ppid(pid: int) -> int | None:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return None
    try:
        return int(stat[stat.rfind(")") + 2:].split()[1])  # field 4, ppid
    except (IndexError, ValueError):
        return None


def own_script_chain(pid: int | None = None, ppid=None, comm=None) -> set[int]:
    """This process and the scripts and shells that started it, up to the first other ancestor.

    merge-when-ready runs the cleanup from the shell that started it, and that shell's cwd is often
    the very worktree the merged PR left: counted as live processes inside, they kept every such
    worktree (its own run printed `kept (active: live process inside: ... python3, ... zsh, ...
    python3)` for three merges in a row). The chain stops at the first ancestor that is not a
    python or a shell, so Claude Code itself, an editor or a game is still counted."""
    pid = os.getpid() if pid is None else pid
    ppid = ppid or proc_ppid
    comm = comm or proc_comm
    chain = {pid}
    cur = ppid(pid)
    while cur and cur > 1 and cur not in chain and comm(cur).startswith(SCRIPT_COMMS):
        chain.add(cur)
        cur = ppid(cur)
    return chain


def process_cwds() -> list[tuple[int, str]]:
    out: list[tuple[int, str]] = []
    own = own_script_chain()
    for name in os.listdir("/proc"):
        if not name.isdigit() or int(name) in own:
            continue
        try:
            cwd = os.readlink(f"/proc/{name}/cwd")
        except OSError:
            continue
        out.append((int(name), cwd.removesuffix(" (deleted)")))
    return out


def proc_comm(pid: int) -> str:
    try:
        return Path(f"/proc/{pid}/comm").read_text().strip()
    except OSError:
        return "?"


def proc_start_ticks(pid: int) -> int | None:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return None
    # comm may hold spaces and parentheses; the fields after the last ')' are fixed.
    rest = stat[stat.rfind(")") + 2:].split()
    try:
        return int(rest[19])  # field 22, starttime
    except (IndexError, ValueError):
        return None


LOCK_PID_RE = re.compile(r"\(pid (\d+)(?: start (\d+))?\)")


def lock_is_stale(reason: str | None) -> bool:
    """A lock that names its owner's pid (Claude Code's agent lock: `claude agent <id> (pid N start
    T)`) is stale when that pid is gone or now belongs to a process started at another time. A lock
    that names no pid is never judged stale."""
    if not reason:
        return False
    m = LOCK_PID_RE.search(reason)
    if not m:
        return False
    pid = int(m.group(1))
    start = proc_start_ticks(pid)
    if start is None:
        return True
    return bool(m.group(2)) and int(m.group(2)) != start


# The lock the Agent tool's `isolation: worktree` puts on its worktree: `claude agent agent-<id> (pid N
# start T)`, the wording of all 10 locks registered in this repo when this was written. The pid is
# the main Claude Code session's, not the agent's, so the lock outlives the agent until that session
# ends: an after-merge cleanup kept an agent's worktree as "active: locked" although the agent had
# handed back its report and the worktree was clean and merged.
AGENT_LOCK_RE = re.compile(r"\Aclaude agent agent-([A-Za-z0-9_-]+) \(pid \d+(?: start \d+)?\)\Z")


def projects_root() -> Path:
    """Where Claude Code keeps its transcripts. `WORKTREE_LEDGER_PROJECTS_ROOT` stands in for it in
    the selftest; Claude Code itself moves it with `CLAUDE_CONFIG_DIR`."""
    override = os.environ.get("WORKTREE_LEDGER_PROJECTS_ROOT")
    if override:
        return Path(override)
    return Path(os.environ.get("CLAUDE_CONFIG_DIR") or os.path.expanduser("~/.claude")) / "projects"


def _agent_status_class():
    """`AgentStatus` of scripts/watch-workflow.py, the reader kitty-tail-agent.py already uses to tell
    whether one agent is still working, so the two cannot disagree. None when it cannot load."""
    import importlib.util
    here = Path(__file__).resolve().parent
    try:
        spec = importlib.util.spec_from_file_location("watch_workflow", here / "watch-workflow.py")
        if spec is None or spec.loader is None:
            return None
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod.AgentStatus
    except Exception:  # noqa: BLE001 - any failure means "cannot tell", which keeps the lock
        return None


def agent_lock_finished(reason: str | None, path: str) -> str | None:
    """Why a Claude Code agent lock on `path` no longer holds anything, or None.

    It is released only when two records the harness writes both say the agent is done:
      * `<projects>/<project>/<session>/subagents/agent-<id>.meta.json` carries `"finished": true`
        and names `path` as its `worktreePath`. Measured over every meta file under
        ~/.claude/projects: 744 carried `finished: true`, and the 6 without it were agents still
        running or cut off with their session; no finished one had its transcript written after it;
      * the main session's transcript, `<project>/<session>.jsonl`, leaves the agent `finished` or
        `stopped` (watch-workflow.py's `AgentStatus`): its last notification is `Agent "<d>"
        finished`, not "is waiting on its own background work", or a TaskStop named it, and no
        SendMessage resumed it since.
    Anything else -- another lock wording, no meta or more than one, a meta for another path, a
    transcript that cannot be read, an agent running, waiting or resumed -- returns None and the lock
    keeps the worktree, as before. A live process inside the worktree is refused on its own in
    `judge`, ahead of the lock."""
    m = AGENT_LOCK_RE.match(reason or "")
    if not m:
        return None
    agent_id = m.group(1)
    pattern = os.path.join(glob.escape(str(projects_root())), "*", "*", "subagents",
                           f"agent-{agent_id}.meta.json")
    metas = [Path(p) for p in glob.glob(pattern)]
    if len(metas) != 1:
        return None
    try:
        meta = json.loads(metas[0].read_text())
    except (OSError, ValueError):
        return None
    if not isinstance(meta, dict) or meta.get("finished") is not True:
        return None
    wt = meta.get("worktreePath")
    if not isinstance(wt, str) or os.path.realpath(wt) != os.path.realpath(path):
        return None
    main_transcript = Path(str(metas[0].parent.parent) + ".jsonl")
    status_cls = _agent_status_class()
    if status_cls is None or not main_transcript.is_file():
        return None
    status = status_cls(str(main_transcript), agent_id)
    needle = agent_id.encode()
    try:
        with main_transcript.open("rb") as fh:
            for raw in fh:  # line by line: one main transcript here measured 206 MB
                if needle in raw:
                    status._line(raw)
    except OSError:
        return None
    if status.state not in ("finished", "stopped"):
        return None
    return f"agent {agent_id} {status.state}: {status.summary}"


# --- pull requests ---------------------------------------------------------------------------------

def fetch_prs(repo: str) -> tuple[list[dict], str | None]:
    if not shutil.which("gh"):
        return [], "gh not found; merged-by-PR status unknown"
    r = run(
        ["gh", "pr", "list", "--state", "all", "--limit", "3000",
         "--json", "number,headRefName,headRefOid,state,mergedAt,url"],
        cwd=repo,
    )
    if r.returncode != 0:
        return [], f"gh pr list failed: {r.stderr.strip()[:200]}"
    try:
        return json.loads(r.stdout), None
    except ValueError:
        return [], "gh pr list returned no JSON"


def prs_by_branch(prs: list[dict]) -> dict[str, list[dict]]:
    out: dict[str, list[dict]] = {}
    for pr in prs:
        out.setdefault(pr.get("headRefName") or "", []).append(pr)
    for lst in out.values():
        lst.sort(key=lambda p: p.get("number") or 0, reverse=True)
    return out


# --- one worktree ----------------------------------------------------------------------------------

@dataclass
class Entry:
    path: str
    branch: str | None
    head: str
    verdict: str = ""
    reasons: list[str] = field(default_factory=list)
    dirty: int = 0
    dirty_files: list[str] = field(default_factory=list)
    unmerged: int = 0          # commits on `HEAD` not in origin/main, patch-equivalent ones dropped
    ahead_raw: int = 0         # commits on `HEAD` not in origin/main, as rev-list counts them
    merged_pr: int | None = None
    open_pr: int | None = None
    upstream: str | None = None
    unpushed: int | None = None
    last_activity: float = 0.0
    age_days: float = 0.0
    live_pids: list[str] = field(default_factory=list)
    locked: str | None = None
    lock_stale: bool = False
    lock_stale_why: str = ""   # why a lock no longer holds: a dead owner pid, or a finished agent
    has_submodule: bool = False
    purpose: str | None = None
    inside: str | None = None  # the registered worktree this one sits inside, other than main
    ignored_kept: list[str] = field(default_factory=list)  # ignored, not disposable: see below


# Ignored paths `git worktree remove` deletes without asking. These are the ones that hold nothing
# a removal loses: build output and tool caches, run logs, the regenerable de-Arxan'd game binaries
# (scripts/dearxan-deobfuscate.rs), and the checkout's own guard state. Measured 2026-12-02 over the
# 92 worktrees the first inventory called removable: 70 held ignored files, and every one of them
# was one of these, plus `vendor/` (a copy of the main checkout's third-party tree, compared file by
# file in `ignored_is_disposable`) and one `docs/recon/*.tsv`, which this list does not cover and so
# keeps its worktree in review.
DISPOSABLE_DIR_PARTS = {"target", "__pycache__", ".ruff_cache", "obj", "node_modules"}
DISPOSABLE_RE = re.compile(
    r"(?:\.log|\.log\.prev)$|(?:^|/)(?:eldenring-deobf[^/]*\.bin|[^/]*\.deobf\.bin|dump-exec\.bin)$"
    r"|^\.cupcake/state/"
)


def same_tree(copy: Path, original: Path) -> bool:
    """Every file under `copy` exists under `original` with the same bytes."""
    import hashlib

    def digest(p: Path) -> str:
        h = hashlib.sha256()
        with p.open("rb") as fh:
            for chunk in iter(lambda: fh.read(1 << 20), b""):
                h.update(chunk)
        return h.hexdigest()

    if copy.is_file() or copy.is_symlink():
        pairs = [(copy, original)]
    else:
        pairs = [(Path(d) / n, original / (Path(d) / n).relative_to(copy))
                 for d, _dirs, files in os.walk(copy) for n in files]
    try:
        for f, o in pairs:
            if f.is_symlink() or not o.is_file() or f.stat().st_size != o.stat().st_size:
                return False
            if digest(f) != digest(o):
                return False
    except OSError:
        return False
    return True


def ignored_is_disposable(rel: str, wt: str, ctx: "Context") -> bool:
    parts = [p for p in rel.rstrip("/").split("/") if p]
    if any(p in DISPOSABLE_DIR_PARTS for p in parts) or DISPOSABLE_RE.search(rel):
        return True
    if rel.rstrip("/") in (".worktrees", ".claude/worktrees"):
        # Disposable only when everything in it is a registered worktree (judged on its own), the
        # `fromsoftware-rs` symlink scripts/lib/pinned-worktree.sh puts beside its gate worktrees,
        # or what is left of a gate worktree: that script itself `rm -rf`s one it cannot reuse.
        # Measured 2026-12-02: 55 nested `.worktrees/` held the symlink, 26 an unregistered
        # `committed-compiles/` holding only `vendor/`.
        base = Path(wt) / rel.rstrip("/")
        try:
            kids = os.listdir(base)
        except OSError:
            return True
        return all(
            os.path.realpath(base / k) in ctx.reg_paths
            or (k == "fromsoftware-rs" and (base / k).is_symlink())
            or (k in PINNED_NAMES and rel.rstrip("/") == ".worktrees")
            for k in kids
        )
    if parts and parts[0] == "vendor":
        return same_tree(Path(wt) / rel.rstrip("/"), Path(ctx.main) / rel.rstrip("/"))
    return False


def admin_dir(path: str) -> Path | None:
    dotgit = Path(path) / ".git"
    try:
        text = dotgit.read_text(errors="replace")
    except OSError:
        return None
    m = re.match(r"gitdir:\s*(.+)", text.strip())
    return Path(m.group(1)) if m else None


def mtime(p: Path) -> float:
    try:
        return p.lstat().st_mtime
    except OSError:
        return 0.0


def inspect(reg: Registered, ctx: "Context") -> Entry:
    e = Entry(path=reg.path, branch=reg.branch, head=reg.head, locked=reg.locked)
    e.purpose = ctx.records.get(reg.path, {}).get("purpose")
    if reg.locked is not None and reg.path != ctx.main:
        if lock_is_stale(reg.locked):
            e.lock_stale = True
            e.lock_stale_why = "its owner pid is gone"
        else:
            why = agent_lock_finished(reg.locked, reg.path)
            if why:
                e.lock_stale = True
                e.lock_stale_why = why
    if reg.path == ctx.main:
        e.verdict = "main"
        return e
    if not os.path.isdir(reg.path):
        e.verdict = "review"
        e.reasons.append("directory is gone (git worktree prune clears it)")
        return e

    st = git(reg.path, "status", "--porcelain=v1", "-z", "--untracked-files=normal",
             "--ignored=matching")
    if st.returncode != 0:
        e.verdict = "review"
        e.reasons.append(f"git status failed: {st.stderr.strip()[:120]}")
        return e
    files: list[str] = []
    ignored: list[str] = []
    parts = st.stdout.split("\0")
    i = 0
    while i < len(parts):
        rec = parts[i]
        i += 1
        if len(rec) < 4:
            continue
        if rec.startswith("!! "):
            ignored.append(rec[3:])
            continue
        files.append(rec[3:])
        if rec[0] in "RC":
            i += 1  # the rename's source path follows as its own record
    e.ignored_kept = [p for p in ignored if not ignored_is_disposable(p, reg.path, ctx)]
    e.dirty = len(files)
    e.dirty_files = files[:10]

    newest = 0.0
    for rel in files[:MAX_STAT_FILES]:
        newest = max(newest, mtime(Path(reg.path) / rel.rstrip("/")))
    adm = admin_dir(reg.path)
    if adm is not None:
        # Not the admin directory's own mtime: it moves whenever any git command in any checkout
        # creates or drops a file in it (measured 2026-12-02: every admin directory read 10:36
        # that day while their `HEAD`, index and reflog were weeks old).
        for p in (adm / "HEAD", adm / "index", adm / "logs" / "HEAD"):
            newest = max(newest, mtime(p))
    ct = git(reg.path, "log", "-1", "--format=%ct", "HEAD")
    if ct.returncode == 0 and ct.stdout.strip().isdigit():
        newest = max(newest, float(ct.stdout.strip()))
    e.last_activity = newest
    e.age_days = max(0.0, (ctx.now - newest) / DAY) if newest else 9999.0

    if ctx.base_ok and reg.head:
        rl = git(reg.path, "rev-list", "--count", f"{BASE_REF}..HEAD")
        e.ahead_raw = int(rl.stdout.strip()) if rl.returncode == 0 and rl.stdout.strip().isdigit() else 0
        e.unmerged = e.ahead_raw
        if e.ahead_raw:
            ch = git(reg.path, "cherry", BASE_REF, "HEAD")
            if ch.returncode == 0:
                e.unmerged = sum(1 for line in ch.stdout.splitlines() if line.startswith("+"))
    elif not ctx.base_ok:
        e.reasons.append(f"{BASE_REF} missing; unmerged commits unknown")

    if reg.branch:
        for pr in ctx.prs.get(reg.branch, []):
            if pr.get("state") == "OPEN" and e.open_pr is None:
                e.open_pr = pr.get("number")
            if pr.get("state") == "MERGED" and e.merged_pr is None:
                oid = pr.get("headRefOid") or ""
                if oid and (oid == reg.head or is_ancestor(reg.path, reg.head, oid)):
                    e.merged_pr = pr.get("number")
        if e.merged_pr is not None and e.unmerged:
            e.reasons.append(f"{e.unmerged} commit(s) not in origin/main, all in merged PR #{e.merged_pr}")
            e.unmerged = 0
        up = git(reg.path, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}")
        if up.returncode == 0 and up.stdout.strip():
            e.upstream = up.stdout.strip()
            ur = git(reg.path, "rev-list", "--count", "@{upstream}..HEAD")
            if ur.returncode == 0 and ur.stdout.strip().isdigit():
                e.unpushed = int(ur.stdout.strip())

    e.has_submodule = any(
        (Path(reg.path) / sub / ".git").exists() for sub in ctx.submodule_paths
    )

    real = os.path.realpath(reg.path)
    for pid, cwd in ctx.cwds:
        if cwd == real or cwd.startswith(real + "/"):
            # A process inside a nested worktree belongs to that one, not to this.
            owner = ctx.owner_of(cwd)
            if owner == real:
                e.live_pids.append(f"{pid} {proc_comm(pid)}")
    return e


def is_ancestor(cwd: str, a: str, b: str) -> bool:
    if not a or not b:
        return False
    if git(cwd, "cat-file", "-e", f"{b}^{{commit}}").returncode != 0:
        return False
    return git(cwd, "merge-base", "--is-ancestor", a, b).returncode == 0


def judge(e: Entry, ctx: "Context") -> None:
    if e.verdict:
        return
    if ctx.is_pinned(e.path):
        e.verdict = "pinned"
        owner = ctx.pinned_owner(e.path)
        e.reasons.append(
            "gate worktree reused for its build cache (scripts/lib/pinned-worktree.sh)"
            + ("" if owner == os.path.realpath(ctx.main) else f"; goes when {owner} goes")
        )
        return
    if e.live_pids:
        e.verdict = "active"
        e.reasons.append("live process inside: " + ", ".join(e.live_pids[:4]))
        return
    if e.locked is not None and not e.lock_stale:
        e.verdict = "active"
        e.reasons.append(f"locked: {e.locked or '(no reason)'}")
        return
    if e.age_days < ACTIVE_WINDOW / DAY:
        e.verdict = "active"
        e.reasons.append(f"touched {e.age_days * 24:.1f} h ago")
        return
    if e.dirty or e.unmerged or e.ignored_kept or not ctx.base_ok:
        e.verdict = "review"
        if e.dirty:
            e.reasons.append(f"{e.dirty} uncommitted file(s)")
        if e.unmerged:
            e.reasons.append(f"{e.unmerged} commit(s) not in origin/main")
        if e.ignored_kept:
            e.reasons.append(
                f"{len(e.ignored_kept)} ignored path(s) a removal would delete: "
                + ", ".join(e.ignored_kept[:3])
            )
        return
    e.verdict = "remove"
    if e.locked is not None:
        e.reasons.append(f"stale lock ({e.lock_stale_why}): {e.locked}")


# --- the whole inventory ---------------------------------------------------------------------------

@dataclass
class Context:
    repo: str
    main: str
    common: Path
    now: float
    base_ok: bool
    prs: dict[str, list[dict]]
    cwds: list[tuple[int, str]]
    records: dict[str, dict]
    submodule_paths: list[str]
    reg_paths: list[str] = field(default_factory=list)

    def is_pinned(self, path: str) -> bool:
        """A gate worktree (`<checkout>/.worktrees/committed-compiles` or `.../pre-push-gate`) of
        any registered checkout: each checkout that ran the gates grew its own."""
        p = Path(os.path.realpath(path))
        return (p.name in PINNED_NAMES and p.parent.name == ".worktrees"
                and str(p.parent.parent) in self.reg_paths)

    def pinned_owner(self, path: str) -> str:
        return str(Path(os.path.realpath(path)).parent.parent)

    def owner_of(self, cwd: str) -> str | None:
        """The registered worktree (realpath) that holds `cwd` most closely."""
        best = None
        for rp in self.reg_paths:
            if (cwd == rp or cwd.startswith(rp + "/")) and (best is None or len(rp) > len(best)):
                best = rp
        return best


def ledger_dir(common: Path) -> Path:
    """`WORKTREE_LEDGER_DIR` stands in for it in scripts/test-cupcake-stop-guards.py."""
    override = os.environ.get("WORKTREE_LEDGER_DIR")
    return Path(override) if override else common / "worktree-ledger"


def load_records(common: Path) -> dict[str, dict]:
    try:
        data = json.loads((ledger_dir(common) / "records.json").read_text())
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def save_records(common: Path, records: dict[str, dict]) -> None:
    d = ledger_dir(common)
    d.mkdir(parents=True, exist_ok=True)
    tmp = d / "records.json.tmp"
    tmp.write_text(json.dumps(records, indent=2, sort_keys=True) + "\n")
    tmp.replace(d / "records.json")


def submodule_paths(main: str) -> list[str]:
    r = git(main, "config", "-f", ".gitmodules", "--get-regexp", r"^submodule\..*\.path$")
    return [line.split(" ", 1)[1] for line in r.stdout.splitlines() if " " in line]


def build_context(repo: str, *, now: float | None = None, fetch: bool = True,
                  prs: list[dict] | None = None, use_gh: bool = True) -> tuple[Context, list[str]]:
    warnings: list[str] = []
    main = main_checkout(repo)
    common = common_dir(repo)
    if fetch:
        f = git(main, "fetch", "--quiet", "origin", "main")
        if f.returncode != 0:
            warnings.append(f"git fetch origin main failed: {f.stderr.strip()[:200]}")
    base_ok = git(main, "rev-parse", "--verify", "--quiet", BASE_REF).returncode == 0
    if prs is None:
        if use_gh:
            prs, warn = fetch_prs(main)
            if warn:
                warnings.append(warn)
        else:
            prs = []
    regs = parse_porcelain(git(main, "worktree", "list", "--porcelain").stdout)
    ctx = Context(
        repo=repo, main=main, common=common, now=time.time() if now is None else now,
        base_ok=base_ok, prs=prs_by_branch(prs), cwds=process_cwds(), records=load_records(common),
        submodule_paths=submodule_paths(main),
        reg_paths=[os.path.realpath(r.path) for r in regs],
    )
    return ctx, warnings


def inventory(ctx: Context, regs: list[Registered] | None = None, jobs: int = 8) -> list[Entry]:
    if regs is None:
        regs = parse_porcelain(git(ctx.main, "worktree", "list", "--porcelain").stdout)
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        entries = list(pool.map(lambda r: inspect(r, ctx), regs))
    for e in entries:
        judge(e, ctx)
    # A worktree with others inside it goes only if every one inside goes too: removing it deletes
    # their directories whatever state they are in.
    by_real = {os.path.realpath(e.path): e for e in entries}
    for e in entries:
        real = os.path.realpath(e.path)
        inner = [o for rp, o in by_real.items() if rp != real and rp.startswith(real + "/")]
        for o in inner:
            o.inside = e.path if e.verdict != "main" else None
        if e.verdict == "remove":
            # Its own gate worktrees go with it, unless one is in use right now.
            blocking = [o for o in inner if o.verdict != "remove" and not (
                o.verdict == "pinned" and not o.live_pids and o.age_days >= ACTIVE_WINDOW / DAY)]
            if blocking:
                e.verdict = "review"
                e.reasons.append(
                    "worktree(s) inside it are not removable: "
                    + ", ".join(f"{o.path} ({o.verdict})" for o in blocking[:3])
                )
    return entries


def write_cache(ctx: Context, entries: list[Entry], warnings: list[str]) -> None:
    d = ledger_dir(ctx.common)
    d.mkdir(parents=True, exist_ok=True)
    tmp = d / "inventory.json.tmp"
    tmp.write_text(json.dumps(
        {"measured_at": ctx.now, "warnings": warnings, "entries": [asdict(e) for e in entries]},
        indent=1,
    ))
    tmp.replace(d / "inventory.json")


# --- removal ---------------------------------------------------------------------------------------

@dataclass
class Removal:
    path: str
    branch: str | None
    removed: bool
    detail: str
    branch_detail: str = ""


def delete_branch(ctx: Context, branch: str, tip: str) -> str:
    if branch in PROTECTED_BRANCHES:
        return f"branch {branch} kept (never deleted)"
    if git(ctx.main, "show-ref", "--verify", "--quiet", f"refs/heads/{branch}").returncode != 0:
        return f"branch {branch} already gone"
    holders = [r for r in parse_porcelain(git(ctx.main, "worktree", "list", "--porcelain").stdout)
               if r.branch == branch]
    if holders:
        return f"branch {branch} kept (checked out at {holders[0].path})"
    d = git(ctx.main, "branch", "-d", branch)
    if d.returncode == 0:
        return f"branch {branch} deleted (git branch -d)"
    cur = git(ctx.main, "rev-parse", "--verify", "--quiet", f"refs/heads/{branch}").stdout.strip()
    if cur and ctx.base_ok and git(ctx.main, "merge-base", "--is-ancestor", cur, BASE_REF).returncode == 0:
        u = git(ctx.main, "update-ref", "-d", f"refs/heads/{branch}", cur)
        if u.returncode == 0:
            return f"branch {branch} deleted (its tip {cur[:10]} is in origin/main)"
    return f"branch {branch} kept: {d.stderr.strip().splitlines()[0] if d.stderr.strip() else 'not fully merged'}"


def remove_one(ctx: Context, e: Entry, *, allow_recent: bool = False, dry_run: bool = False) -> Removal:
    """Remove one worktree after inspecting it again. `allow_recent` lifts the 24 h rule only (the
    after-merge cleanup, whose PR merged minutes ago); every other refusal stands."""
    reg = next((r for r in parse_porcelain(git(ctx.main, "worktree", "list", "--porcelain").stdout)
                if r.path == e.path), None)
    if reg is None:
        return Removal(e.path, e.branch, False, "no longer registered")
    ctx.cwds = process_cwds()
    fresh = inspect(reg, ctx)
    judge(fresh, ctx)
    if allow_recent and fresh.verdict == "active" and not fresh.live_pids and (
        fresh.locked is None or fresh.lock_stale
    ):
        fresh.verdict = ""
        fresh.reasons = []
        saved = fresh.age_days
        fresh.age_days = 9999.0
        judge(fresh, ctx)
        fresh.age_days = saved
    if fresh.verdict != "remove":
        return Removal(e.path, e.branch, False, f"kept ({fresh.verdict}: {'; '.join(fresh.reasons)})")
    real = os.path.realpath(e.path)
    regs = parse_porcelain(git(ctx.main, "worktree", "list", "--porcelain").stdout)
    inner = [r for r in regs
             if os.path.realpath(r.path) != real and os.path.realpath(r.path).startswith(real + "/")]
    # Only its own gate worktrees may still be inside, and only idle ones; they go first, with
    # --force, as scripts/lib/pinned-worktree.sh itself replaces them: their content is a
    # checkout of a commit plus a build cache.
    for r in inner:
        if not ctx.is_pinned(r.path) or ctx.pinned_owner(r.path) != real:
            return Removal(e.path, e.branch, False, f"kept (worktree still inside it: {r.path})")
        g = inspect(r, ctx)
        recent = g.age_days < ACTIVE_WINDOW / DAY and not allow_recent
        if g.live_pids or recent or (r.locked is not None and not g.lock_stale):
            return Removal(e.path, e.branch, False, f"kept (its gate worktree {r.path} is in use)")
    if dry_run:
        return Removal(e.path, e.branch, True, "would remove"
                       + (f" with {len(inner)} gate worktree(s) inside" if inner else ""))
    for r in sorted(inner, key=lambda r: r.path.count("/"), reverse=True):
        if r.locked is not None:
            git(ctx.main, "worktree", "unlock", r.path)
        gr = git(ctx.main, "worktree", "remove", "--force", r.path)
        if gr.returncode != 0:
            return Removal(e.path, e.branch, False,
                           f"kept (removing its gate worktree {r.path} failed: {gr.stderr.strip()[:160]})")
    if fresh.locked is not None:
        u = git(ctx.main, "worktree", "unlock", e.path)
        if u.returncode != 0:
            return Removal(e.path, e.branch, False, f"kept (unlock failed: {u.stderr.strip()[:120]})")
    r = git(ctx.main, "worktree", "remove", e.path)
    if r.returncode != 0 and "submodule" in r.stderr and fresh.dirty == 0:
        # git refuses any tree with a populated submodule; the status just read shows the tree,
        # submodule included, clean.
        r = git(ctx.main, "worktree", "remove", "--force", e.path)
    if r.returncode != 0:
        return Removal(e.path, e.branch, False, f"kept (git worktree remove: {r.stderr.strip()[:200]})")
    ctx.reg_paths = [p for p in ctx.reg_paths if p != real]
    if e.path in ctx.records:
        del ctx.records[e.path]
        save_records(ctx.common, ctx.records)
    bd = delete_branch(ctx, fresh.branch, fresh.head) if fresh.branch else "detached, no branch"
    return Removal(e.path, e.branch, True, "removed", bd)


def prune(ctx: Context, entries: list[Entry], *, dry_run: bool = False) -> list[Removal]:
    out = []
    targets = sorted((e for e in entries if e.verdict == "remove"),
                     key=lambda e: e.path.count("/"), reverse=True)
    for e in targets:
        out.append(remove_one(ctx, e, dry_run=dry_run))
    return out


# --- after a merge ---------------------------------------------------------------------------------

LOCAL_MAIN = "main"


def fast_forward_main(repo: str, *, dry_run: bool = False) -> tuple[bool, str]:
    """Bring the local `main` branch up to origin/main, by fast-forward only. Returns (ok, line).

    User words: "you have told me to review a lot of work but your agent isn't using it because
    you never pull main". Merges land on GitHub and origin/main moves on every fetch, but nothing
    moved the local `main` ref, so a worktree branched from it, or the main checkout itself, read
    code from before the merges.

    It never forces and never resets. When no worktree has `main` checked out, the ref moves with
    `git fetch . refs/remotes/origin/main:refs/heads/main`, which git itself refuses unless it is a
    fast-forward and refuses for a branch checked out anywhere. When a worktree has it checked out,
    that tree moves with `git merge --ff-only` only when `git status --porcelain` reports nothing,
    untracked files included. Diverged, dirty, or a failed git call: nothing changes, ok is False,
    and the line says why. A local `main` that already contains origin/main is left alone, ok."""
    main = main_checkout(repo)
    remote = git(main, "rev-parse", "--verify", "--quiet", BASE_REF).stdout.strip()
    if not remote:
        return False, f"local {LOCAL_MAIN} not fast-forwarded: {BASE_REF} does not exist"
    local = git(main, "rev-parse", "--verify", "--quiet", f"refs/heads/{LOCAL_MAIN}").stdout.strip()
    if not local:
        return True, f"local {LOCAL_MAIN}: no such branch here; nothing to fast-forward"
    if local == remote:
        return True, f"local {LOCAL_MAIN} is at origin/main ({remote[:12]})"
    if is_ancestor(main, remote, local):
        return True, f"local {LOCAL_MAIN} ({local[:12]}) already contains origin/main ({remote[:12]}); left alone"
    if not is_ancestor(main, local, remote):
        return False, (f"local {LOCAL_MAIN} not fast-forwarded: it ({local[:12]}) and origin/main "
                       f"({remote[:12]}) have diverged; nothing was changed")
    holder = next((r.path for r in parse_porcelain(git(main, "worktree", "list", "--porcelain").stdout)
                   if r.branch == LOCAL_MAIN), None)
    move = f"{local[:12]} -> {remote[:12]}"
    if holder is None:
        if dry_run:
            return True, f"local {LOCAL_MAIN} would fast-forward {move} (ref only, not checked out)"
        r = git(main, "fetch", "--quiet", ".", f"{BASE_REF}:refs/heads/{LOCAL_MAIN}")
        if r.returncode != 0:
            return False, (f"local {LOCAL_MAIN} not fast-forwarded: git fetch . refused: "
                           f"{(r.stderr or r.stdout).strip()[:200]}")
        return True, f"local {LOCAL_MAIN} fast-forwarded {move} (ref only, not checked out)"
    st = git(holder, "status", "--porcelain")
    if st.returncode != 0:
        return False, (f"local {LOCAL_MAIN} not fast-forwarded: git status failed in {holder}: "
                       f"{st.stderr.strip()[:200]}")
    dirty = [ln for ln in st.stdout.splitlines() if ln.strip()]
    if dirty:
        return False, (f"local {LOCAL_MAIN} not fast-forwarded: it is checked out in {holder}, which "
                       f"has {len(dirty)} uncommitted or untracked path(s) (first: {dirty[0][3:]}); "
                       "commit or remove them, then run `git merge --ff-only origin/main` there")
    if dry_run:
        return True, f"local {LOCAL_MAIN} would fast-forward {move} in {holder}"
    r = git(holder, "merge", "--ff-only", "--quiet", BASE_REF)
    if r.returncode != 0:
        return False, (f"local {LOCAL_MAIN} not fast-forwarded: git merge --ff-only refused in {holder}: "
                       f"{(r.stderr or r.stdout).strip()[:200]}")
    return True, f"local {LOCAL_MAIN} fast-forwarded {move} in {holder}"


def after_merge(repo: str, pr: int, *, dry_run: bool = False, pr_info: dict | None = None,
                fetch: bool = True) -> tuple[int, list[str]]:
    """Remove the worktree(s) of a merged PR's head branch, under the same refusals as --prune
    except the 24 h rule, and fast-forward the local `main` to origin/main (`fast_forward_main`).
    Returns (exit code, lines to print): 0 removed or nothing to remove and main is current,
    1 something was kept for review, 2 the PR is not merged or cannot be read, 3 nothing was kept
    but the local `main` could not be fast-forwarded."""
    lines: list[str] = []
    main = main_checkout(repo)
    if pr_info is None:
        r = run(["gh", "pr", "view", str(pr), "--json", "number,state,headRefName,headRefOid,url"],
                cwd=main)
        if r.returncode != 0:
            return 2, [f"gh pr view {pr} failed: {r.stderr.strip()[:200]}"]
        try:
            pr_info = json.loads(r.stdout)
        except ValueError:
            return 2, [f"gh pr view {pr} returned no JSON"]
    if pr_info.get("state") != "MERGED":
        return 2, [f"PR #{pr} is {pr_info.get('state')}, not merged; nothing removed"]
    branch = pr_info.get("headRefName") or ""
    ctx, warnings = build_context(repo, fetch=fetch, prs=[{**pr_info, "number": pr}])
    lines += [f"warning: {w}" for w in warnings]
    # Before the removals: `git branch -d` judges "fully merged" against the main checkout's `HEAD`.
    main_ok, main_line = fast_forward_main(repo, dry_run=dry_run)
    lines.append(main_line)
    regs = [r for r in parse_porcelain(git(main, "worktree", "list", "--porcelain").stdout)
            if r.branch == branch and r.path != ctx.main]
    if not regs:
        lines.append(f"PR #{pr} ({branch}): no worktree holds the branch")
        if git(main, "show-ref", "--verify", "--quiet", f"refs/heads/{branch}").returncode == 0 and not dry_run:
            lines.append(delete_branch(ctx, branch, ""))
        return (0 if main_ok else 3), lines
    code = 0
    for reg in regs:
        e = Entry(path=reg.path, branch=reg.branch, head=reg.head)
        res = remove_one(ctx, e, allow_recent=True, dry_run=dry_run)
        if res.removed:
            lines.append(f"PR #{pr}: {res.detail} {res.path}" + (f"; {res.branch_detail}" if res.branch_detail else ""))
        else:
            code = 1
            lines.append(f"PR #{pr}: {res.path} {res.detail}")
    if code == 0 and not main_ok:
        code = 3
    return code, lines


# --- output ----------------------------------------------------------------------------------------

ORDER = ("review", "remove", "active", "pinned", "main")


def short(path: str, main: str) -> str:
    return path[len(main) + 1:] if path.startswith(main + "/") else path


def fmt_age(days: float) -> str:
    if days >= 9999:
        return "?"
    if days < 1:
        return f"{days * 24:.0f}h"
    return f"{days:.0f}d"


def table(entries: list[Entry], main: str) -> str:
    lines = []
    for verdict in ORDER:
        group = [e for e in entries if e.verdict == verdict]
        if not group:
            continue
        group.sort(key=lambda e: -e.age_days)
        lines.append(f"== {verdict} ({len(group)})")
        lines.append(f"  {'age':>5} {'dirty':>5} {'unmrg':>5}  {'PR':>6}  {'branch':<44} path")
        for e in group:
            pr = f"#{e.merged_pr}m" if e.merged_pr else (f"#{e.open_pr}" if e.open_pr else "")
            lines.append(
                f"  {fmt_age(e.age_days):>5} {e.dirty:>5} {e.unmerged:>5}  {pr:>6}  "
                f"{(e.branch or '(detached)')[:44]:<44} {short(e.path, main)}"
            )
            extra = [r for r in e.reasons if verdict not in ("main",)]
            if e.purpose:
                extra.insert(0, f"purpose: {e.purpose}")
            if extra and verdict != "remove":
                lines.append(f"  {'':>5} {'':>5} {'':>5}  {'':>6}  -> {'; '.join(extra)}")
    counts = {v: sum(1 for e in entries if e.verdict == v) for v in ORDER}
    lines.append(
        f"{len(entries)} worktrees: " + ", ".join(f"{counts[v]} {v}" for v in ORDER if counts[v])
        + "   (PR column: #N open, #Nm merged)"
    )
    return "\n".join(lines)


def context_line(common: Path, now: float) -> str:
    """The SessionStart report: removable and review worktrees idle for a week or more, from the
    cache. Empty when there are none or when no inventory has been taken yet."""
    try:
        data = json.loads((ledger_dir(common) / "inventory.json").read_text())
    except (OSError, ValueError):
        return ""
    measured = float(data.get("measured_at") or 0)
    entries = data.get("entries") or []
    old = [e for e in entries
           if e.get("last_activity") and (now - float(e["last_activity"])) / DAY >= CONTEXT_MIN_AGE_DAYS]
    rem = sum(1 for e in old if e.get("verdict") == "remove")
    rev = sum(1 for e in old if e.get("verdict") == "review")
    if not rem and not rev:
        return ""
    age_h = (now - measured) / 3600
    return (
        f"WORKTREES (python3 scripts/worktree-ledger.py, inventory taken {age_h:.0f} h ago): of "
        f"{len(entries)} worktrees, {rem} idle over {CONTEXT_MIN_AGE_DAYS} days are removable (clean, "
        f"nothing unmerged, no live process) and {rev} idle over {CONTEXT_MIN_AGE_DAYS} days hold "
        "uncommitted or unmerged work to review. `python3 scripts/worktree-ledger.py --prune` deletes "
        "the removable ones; each review one is finished, pushed or deleted by whoever made it. After "
        "a PR merges, `python3 scripts/after-merge-cleanup.py <N>` removes its worktree."
    )


def spawn_refresh(repo: str, common: Path) -> None:
    """Start a detached `--refresh` when the cache is missing or old. A lock file keeps it to one."""
    if os.environ.get("WORKTREE_LEDGER_NO_REFRESH"):
        return
    cache = ledger_dir(common) / "inventory.json"
    lock = ledger_dir(common) / "refresh.lock"
    now = time.time()
    if cache.exists() and now - mtime(cache) < CACHE_MAX_AGE:
        return
    if lock.exists() and now - mtime(lock) < 600:
        return
    ledger_dir(common).mkdir(parents=True, exist_ok=True)
    lock.write_text(str(os.getpid()))
    try:
        subprocess.Popen(
            [sys.executable, os.path.abspath(__file__), "--repo", repo, "--refresh"],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            start_new_session=True, env=git_env(),
        )
    except OSError:
        pass


# --- selftest --------------------------------------------------------------------------------------

def selftest_fast_forward_main(check) -> None:
    """The local `main` after a merge: moved when behind, left alone when dirty or diverged."""
    with tempfile.TemporaryDirectory(prefix="worktree-ledger-ffmain-") as tmp:
        t = Path(tmp)
        env_id = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main",
                  "-c", "commit.gpgsign=false"]

        def g(cwd: Path, *args: str) -> str:
            r = run(["git", *env_id, "-C", str(cwd), *args])
            if r.returncode != 0:
                raise SystemExit(f"selftest setup: git {' '.join(args)} failed: {r.stderr}")
            return r.stdout.strip()

        origin = t / "origin.git"
        run(["git", *env_id, "init", "-q", "--bare", str(origin)])
        github = t / "github"  # stands in for merges landing on GitHub
        run(["git", *env_id, "clone", "-q", str(origin), str(github)])
        (github / "a.txt").write_text("a\n")
        g(github, "add", "a.txt")
        g(github, "commit", "-q", "-m", "base")
        g(github, "push", "-q", "origin", "HEAD:main")
        local = t / "local"
        run(["git", *env_id, "clone", "-q", str(origin), str(local)])
        n = [0]

        def land() -> str:
            """A merge lands on origin, and the local clone fetches it (as after_merge does)."""
            n[0] += 1
            (github / f"m{n[0]}.txt").write_text(f"{n[0]}\n")
            g(github, "add", f"m{n[0]}.txt")
            g(github, "commit", "-q", "-m", f"merge {n[0]}")
            g(github, "push", "-q", "origin", "HEAD:main")
            g(local, "fetch", "-q", "origin", "main")
            return g(github, "rev-parse", "HEAD")

        def ref() -> str:
            return g(local, "rev-parse", "refs/heads/main")

        # Behind, checked out in the main checkout, clean: the tree and the ref move.
        tip = land()
        ok, line = fast_forward_main(str(local))
        check(ok and ref() == tip and g(local, "rev-parse", "HEAD") == tip
              and (local / f"m{n[0]}.txt").is_file(),
              f"ff-main: checked-out clean main fast-forwards, tree included ({line})")
        ok, line = fast_forward_main(str(local))
        check(ok and "is at origin/main" in line, f"ff-main: a current main is left as is ({line})")

        # Behind, not checked out anywhere: only the ref moves, the checkout stays where it is.
        g(local, "switch", "-q", "-c", "feat/elsewhere")
        tip = land()
        ok, line = fast_forward_main(str(local))
        check(ok and ref() == tip and g(local, "branch", "--show-current") == "feat/elsewhere"
              and not (local / f"m{n[0]}.txt").exists() and "ref only" in line,
              f"ff-main: main not checked out -> ref updated, no working tree touched ({line})")

        # Checked out and dirty: nothing changes, and the line says why.
        g(local, "switch", "-q", "main")
        before = land()
        before_local = ref()
        (local / "a.txt").write_text("edited\n")
        ok, line = fast_forward_main(str(local))
        check(not ok and ref() == before_local and before_local != before
              and (local / "a.txt").read_text() == "edited\n" and "uncommitted" in line and str(local) in line,
              f"ff-main: dirty checked-out main is left alone with a message ({line})")
        (local / "a.txt").write_text("a\n")
        (local / "scratch.txt").write_text("x\n")
        ok, line = fast_forward_main(str(local))
        check(not ok and ref() == before_local and "scratch.txt" in line,
              f"ff-main: an untracked file counts as dirty ({line})")
        os.remove(local / "scratch.txt")

        # Diverged: a local commit on main that origin lacks. Nothing changes; after_merge exits 3.
        (local / "l.txt").write_text("l\n")
        g(local, "add", "l.txt")
        g(local, "commit", "-q", "-m", "local-only")
        mine = ref()
        ok, line = fast_forward_main(str(local))
        check(not ok and ref() == mine and "diverged" in line,
              f"ff-main: diverged main is left alone with a message ({line})")
        g(local, "switch", "-q", "feat/elsewhere")
        ok, line = fast_forward_main(str(local))
        check(not ok and ref() == mine and "diverged" in line,
              f"ff-main: diverged main not checked out is left alone too ({line})")
        code, lines = after_merge(str(local), 30, pr_info={"state": "MERGED", "headRefName": "feat/gone",
                                                            "headRefOid": before}, fetch=False)
        check(code == 3 and ref() == mine and any("diverged" in ln for ln in lines),
              f"ff-main: after_merge exits 3 when main cannot fast-forward ({lines})")

        # after_merge moves a main that is merely behind, and exits 0.
        g(local, "branch", "-f", "main", before_local)
        tip = land()
        code, lines = after_merge(str(local), 31, pr_info={"state": "MERGED", "headRefName": "feat/gone",
                                                            "headRefOid": tip}, fetch=False)
        check(code == 0 and ref() == tip and any("fast-forwarded" in ln for ln in lines),
              f"ff-main: after_merge fast-forwards a behind main and exits 0 ({lines})")


def selftest() -> int:
    failures: list[str] = []

    def check(cond: bool, what: str) -> None:
        print(("ok   " if cond else "FAIL ") + what)
        if not cond:
            failures.append(what)

    # The cleanup's own chain: python <- python <- zsh, then Claude Code, which stays counted.
    tree = {50: (40, "python3"), 40: (30, "python3"), 30: (20, "zsh"), 20: (1, "claude"), 1: (0, "systemd")}
    chain = own_script_chain(50, ppid=lambda p: tree.get(p, (None, ""))[0],
                             comm=lambda p: tree.get(p, (None, "?"))[1])
    check(chain == {50, 40, 30}, f"own chain is the scripts and shell, not claude ({sorted(chain)})")
    chain = own_script_chain(50, ppid=lambda p: {50: 7}.get(p), comm=lambda p: "nvim")
    check(chain == {50}, f"own chain stops at a non-script parent ({sorted(chain)})")
    check(os.getpid() not in {pid for pid, _ in process_cwds()}, "process_cwds leaves out this process")

    with tempfile.TemporaryDirectory(prefix="worktree-ledger-selftest-") as tmp:
        t = Path(tmp)
        env_id = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main",
                  "-c", "commit.gpgsign=false"]

        def g(cwd: Path, *args: str) -> str:
            r = run(["git", *env_id, "-C", str(cwd), *args])
            if r.returncode != 0:
                raise SystemExit(f"selftest setup: git {' '.join(args)} failed: {r.stderr}")
            return r.stdout.strip()

        origin = t / "origin.git"
        run(["git", *env_id, "init", "-q", "--bare", str(origin)])
        main = t / "main"
        run(["git", *env_id, "clone", "-q", str(origin), str(main)])
        (main / "a.txt").write_text("a\n")
        # as in this repo
        (main / ".gitignore").write_text(".worktrees/\ntarget/\n*.log\n/investigations/\n/vendor/\n")
        (main / "vendor").mkdir()
        (main / "vendor" / "lib.c").write_text("int x;\n")
        g(main, "add", "a.txt", ".gitignore")
        g(main, "commit", "-q", "-m", "base")
        g(main, "push", "-q", "origin", "HEAD:main")
        wts = main / ".worktrees"

        def wt(name: str, *add: str) -> Path:
            p = wts / name
            g(main, "worktree", "add", "-q", *add, str(p))
            return p

        # merged by a merge commit
        merged = wt("merged", "-b", "feat/merged")
        (merged / "m.txt").write_text("m\n")
        g(merged, "add", "m.txt")
        g(merged, "commit", "-q", "-m", "merged work")
        g(main, "merge", "-q", "--no-ff", "-m", "merge feat/merged", "feat/merged")
        # ignored files a removal may delete: build output, a log, a copy of main's vendor tree
        (merged / "target" / "debug").mkdir(parents=True)
        (merged / "target" / "debug" / "x.rlib").write_text("rlib\n")
        (merged / "run.log").write_text("log\n")
        (merged / "vendor").mkdir()
        (merged / "vendor" / "lib.c").write_text("int x;\n")
        # what scripts/lib/pinned-worktree.sh leaves beside and of a gate worktree
        (merged / ".worktrees" / "committed-compiles" / "vendor").mkdir(parents=True)
        (merged / ".worktrees" / "fromsoftware-rs").symlink_to(t)
        # ignored files it may not: research notes, and a vendor file main lacks
        keepdata = wt("keepdata", "-b", "feat/keepdata")
        (keepdata / "investigations").mkdir()
        (keepdata / "investigations" / "notes.md").write_text("findings\n")
        (keepdata / "vendor").mkdir()
        (keepdata / "vendor" / "lib.c").write_text("int y;\n")
        # dirty
        dirty = wt("dirty", "-b", "feat/dirty")
        (dirty / "scratch.txt").write_text("x\n")
        # unmerged commit
        unmerged = wt("unmerged", "-b", "feat/unmerged")
        (unmerged / "u.txt").write_text("u\n")
        g(unmerged, "add", "u.txt")
        g(unmerged, "commit", "-q", "-m", "unmerged work")
        # squash-merged: its commit is not in main, but its PR merged with this head
        squash = wt("squash", "-b", "feat/squash")
        (squash / "s.txt").write_text("s\n")
        g(squash, "add", "s.txt")
        g(squash, "commit", "-q", "-m", "squashed work")
        squash_head = g(squash, "rev-parse", "HEAD")
        # clean, merged, but touched recently
        recent = wt("recent", "-b", "feat/recent")
        # clean, with a live process inside
        live = wt("live", "-b", "feat/live")
        # locked by a live owner, and locked by a dead Claude Code agent
        locked = wt("locked", "-b", "feat/locked")
        g(main, "worktree", "lock", "--reason", "in use by a person", str(locked))
        stale = wt("stale", "-b", "feat/stale")
        g(main, "worktree", "lock", "--reason", "claude agent agent-x (pid 999999999 start 1)", str(stale))
        # detached at the base commit
        detached = wt("detached", "--detach")
        # a pinned gate worktree
        pinned = wt("committed-compiles", "--detach")
        # a clean parent with a dirty worktree inside it
        parent = wt("parent", "-b", "feat/parent")
        child = parent / ".worktrees" / "child"
        g(main, "worktree", "add", "-q", "-b", "feat/child", str(child))
        (child / "c.txt").write_text("c\n")
        # a clean, idle worktree with its own gate worktree inside: both go
        withgate = wt("withgate", "-b", "feat/withgate")
        gate = withgate / ".worktrees" / "pre-push-gate"
        g(main, "worktree", "add", "-q", "--detach", str(gate))
        g(main, "push", "-q", "origin", "HEAD:main")
        g(main, "fetch", "-q", "origin")

        # Everything happened "now"; judge it ten days later, except `recent`, touched an hour
        # before that.
        later = time.time() + 10 * DAY
        adm = admin_dir(str(recent))
        assert adm is not None
        os.utime(adm / "index", (later - 3600, later - 3600))
        os.utime(adm / "HEAD", (later - 3600, later - 3600))
        sleeper = subprocess.Popen(["sleep", "60"], cwd=str(live))
        # Transcripts the agent-lock checks read: the selftest's own, never the real ones.
        projects = t / "projects"
        saved_root = os.environ.get("WORKTREE_LEDGER_PROJECTS_ROOT")
        os.environ["WORKTREE_LEDGER_PROJECTS_ROOT"] = str(projects)
        try:
            prs = [
                {"number": 7, "headRefName": "feat/squash", "headRefOid": squash_head,
                 "state": "MERGED", "url": "u7"},
                {"number": 8, "headRefName": "feat/unmerged", "headRefOid": "0" * 40,
                 "state": "OPEN", "url": "u8"},
            ]
            ctx, warns = build_context(str(main), now=later, fetch=False, prs=prs)
            entries = inventory(ctx)
            v = {short(e.path, ctx.main): e for e in entries}
            check(warns == [], f"no warnings ({warns})")
            check(v[str(main)].verdict == "main", "main checkout is `main`")
            check(v[".worktrees/merged"].verdict == "remove", "merge-commit merged, clean, idle -> remove")
            check(v[".worktrees/merged"].ignored_kept == [], "target/, *.log and a vendor copy are disposable")
            check(v[".worktrees/keepdata"].verdict == "review"
                  and sorted(v[".worktrees/keepdata"].ignored_kept) == ["investigations/", "vendor/"],
                  f"ignored notes and a differing vendor tree -> review ({v['.worktrees/keepdata'].ignored_kept})")
            check(v[".worktrees/dirty"].verdict == "review" and v[".worktrees/dirty"].dirty == 1,
                  "untracked file -> review, dirty 1")
            check(v[".worktrees/unmerged"].verdict == "review" and v[".worktrees/unmerged"].unmerged == 1,
                  "commit not in origin/main -> review, unmerged 1")
            check(v[".worktrees/unmerged"].open_pr == 8, "open PR is reported")
            check(v[".worktrees/squash"].verdict == "remove" and v[".worktrees/squash"].merged_pr == 7,
                  "squash-merged PR head -> remove, merged_pr 7")
            check(v[".worktrees/recent"].verdict == "active", "touched 1 h ago -> active")
            check(v[".worktrees/live"].verdict == "active" and v[".worktrees/live"].live_pids,
                  "live process cwd inside -> active")
            check(v[".worktrees/locked"].verdict == "active", "live lock -> active")
            check(v[".worktrees/stale"].verdict == "remove" and v[".worktrees/stale"].lock_stale,
                  "dead agent's lock -> stale, remove")
            check(v[".worktrees/detached"].verdict == "remove", "detached at a main commit -> remove")
            check(v[".worktrees/committed-compiles"].verdict == "pinned", "gate worktree -> pinned")
            check(v[".worktrees/parent/.worktrees/child"].verdict == "review", "dirty nested child -> review")
            check(v[".worktrees/parent"].verdict == "review" and any("inside" in r for r in v[".worktrees/parent"].reasons),
                  "parent of a review worktree -> review")
            check(v[".worktrees/withgate/.worktrees/pre-push-gate"].verdict == "pinned",
                  "a nested gate worktree -> pinned")
            check(v[".worktrees/withgate"].verdict == "remove", "an idle gate worktree inside does not block")
            check(context_line(ctx.common, later) == "", "no cache yet -> no context line")
            write_cache(ctx, entries, warns)
            line = context_line(ctx.common, later)
            check("5 idle over 7 days are removable" in line and "5 idle over 7 days hold" in line,
                  f"context line counts week-old remove/review ({line[:140]})")

            # --record shows up, and goes with the worktree
            ctx.records[str(merged)] = {"purpose": "selftest", "recorded_at": later}
            save_records(ctx.common, ctx.records)

            removed = prune(ctx, entries)
            gone = {short(r.path, ctx.main) for r in removed if r.removed}
            check(gone == {".worktrees/merged", ".worktrees/squash", ".worktrees/stale", ".worktrees/detached",
                           ".worktrees/withgate"},
                  f"prune removed exactly the remove set ({sorted(gone)})")
            check(not gate.exists() and str(gate) not in g(main, "worktree", "list"),
                  "the gate worktree inside went with it")
            for keep in (dirty, unmerged, recent, live, locked, pinned, parent, child, keepdata):
                check(keep.is_dir(), f"kept {keep.name}")
            check(not merged.exists() and not squash.exists(), "removed directories are gone")
            branches = set(g(main, "branch", "--format=%(refname:short)").split())
            check("feat/merged" not in branches, "merged branch deleted")
            check("feat/squash" in branches, "squash-merged branch kept (not fully merged into origin/main)")
            check("feat/stale" not in branches, "stale-locked merged branch deleted")
            check(str(merged) not in load_records(ctx.common), "record dropped with its worktree")
            sq = next(r for r in removed if r.path == str(squash))
            check("kept" in sq.branch_detail, f"squash branch detail says kept ({sq.branch_detail})")

            # after-merge: lifts only the 24 h rule
            (recent / "late.txt").write_text("late\n")
            code, lines = after_merge(str(main), 9, pr_info={"state": "MERGED", "headRefName": "feat/recent",
                                                              "headRefOid": g(recent, "rev-parse", "HEAD")}, fetch=False)
            check(code == 1 and recent.is_dir(), f"after-merge keeps a dirty recent worktree ({lines})")
            os.remove(recent / "late.txt")
            code, lines = after_merge(str(main), 9, pr_info={"state": "MERGED", "headRefName": "feat/recent",
                                                              "headRefOid": g(main, "rev-parse", "HEAD")}, fetch=False)
            check(code == 0 and not recent.exists(), f"after-merge removes a clean recent worktree ({lines})")
            code, lines = after_merge(str(main), 10, pr_info={"state": "MERGED", "headRefName": "feat/live",
                                                               "headRefOid": g(main, "rev-parse", "HEAD")}, fetch=False)
            check(code == 1 and live.is_dir(), "after-merge keeps a worktree with a live process")
            code, lines = after_merge(str(main), 11, pr_info={"state": "OPEN", "headRefName": "feat/dirty"}, fetch=False)
            check(code == 2 and dirty.is_dir(), "after-merge refuses an unmerged PR")

            # after-merge and the Agent tool's lock, which names the main session's pid: alive (this
            # process) for as long as that session runs, whether or not its agent has finished.
            live_owner = f"(pid {os.getpid()} start {proc_start_ticks(os.getpid())})"
            session = projects / "-proj" / "sess-1"
            (session / "subagents").mkdir(parents=True)
            transcript: list[dict] = []

            def notify(aid: str, summary: str) -> None:
                transcript.append({"type": "user", "isSidechain": False, "message": {
                    "role": "user", "content": f"<task-notification>\n<task-id>{aid}</task-id>\n"
                    f"<status>completed</status>\n<summary>Agent \"{aid}\" {summary}</summary>\n"
                    "</task-notification>"}})

            def agent_wt(name: str, aid: str, finished: bool, wt_path: Path | None = None) -> Path:
                p = wt(name, "-b", f"feat/{name}")
                g(main, "worktree", "lock", "--reason", f"claude agent agent-{aid} {live_owner}", str(p))
                meta: dict = {"worktreePath": str(wt_path or p), "description": name}
                if finished:
                    meta["finished"] = True
                (session / "subagents" / f"agent-{aid}.meta.json").write_text(json.dumps(meta))
                return p

            done_id, run_id, resumed_id, other_id = ("a" + c * 16 for c in "1234")
            done = agent_wt("agent-done", done_id, True)
            notify(done_id, "is waiting on its own background work")
            notify(done_id, "finished")
            running = agent_wt("agent-running", run_id, False)
            resumed = agent_wt("agent-resumed", resumed_id, True)
            notify(resumed_id, "finished")
            transcript.append({"type": "user", "isSidechain": False, "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1",
                 "content": json.dumps({"success": True, "resumedAgentId": resumed_id})}]}})
            elsewhere = agent_wt("agent-elsewhere", other_id, True, wt_path=t / "not-this-tree")
            notify(other_id, "finished")
            (projects / "-proj" / "sess-1.jsonl").write_text(
                "".join(json.dumps(ev) + "\n" for ev in transcript))

            def merged_pr(n: int, branch: str) -> tuple[int, list[str]]:
                return after_merge(str(main), n, pr_info={"state": "MERGED", "headRefName": branch,
                                                          "headRefOid": g(main, "rev-parse", "HEAD")},
                                   fetch=False)

            code, lines = merged_pr(12, "feat/agent-done")
            check(code == 0 and not done.exists() and "feat/agent-done" not in g(main, "branch"),
                  f"after-merge unlocks and removes a finished agent's locked worktree ({lines})")
            code, lines = merged_pr(13, "feat/agent-running")
            check(code == 1 and running.is_dir() and any("locked: claude agent" in ln for ln in lines),
                  f"after-merge keeps a still-running agent's locked worktree ({lines})")
            code, lines = merged_pr(14, "feat/agent-resumed")
            check(code == 1 and resumed.is_dir(),
                  f"after-merge keeps an agent resumed after it finished ({lines})")
            code, lines = merged_pr(15, "feat/agent-elsewhere")
            check(code == 1 and elsewhere.is_dir(),
                  f"after-merge keeps a tree whose agent's record names another path ({lines})")
            code, lines = merged_pr(16, "feat/locked")
            check(code == 1 and locked.is_dir() and any("in use by a person" in ln for ln in lines),
                  f"after-merge keeps a worktree under a lock that is not an agent's ({lines})")
            check(agent_lock_finished(f"claude agent agent-{done_id} {live_owner}", str(running)) is None
                  and agent_lock_finished("in use by a person", str(locked)) is None,
                  "a finished agent's record releases only its own tree, and only an agent lock")
        finally:
            sleeper.kill()
            sleeper.wait()
            if saved_root is None:
                os.environ.pop("WORKTREE_LEDGER_PROJECTS_ROOT", None)
            else:
                os.environ["WORKTREE_LEDGER_PROJECTS_ROOT"] = saved_root

        check(parse_porcelain("worktree /x\nHEAD ab\nbranch refs/heads/f/g\nlocked\n\nworktree /y\nHEAD cd\ndetached\nprunable gitdir file points to non-existent location\n")
              == [Registered("/x", "ab", "f/g", "", False), Registered("/y", "cd", None, None, True)],
              "porcelain parser")
        check(lock_is_stale("claude agent a (pid 999999999 start 5)") and not lock_is_stale("by hand")
              and not lock_is_stale(f"claude agent a (pid {os.getpid()} start {proc_start_ticks(os.getpid())})"),
              "stale lock detection")

    selftest_fast_forward_main(check)
    print(f"{'FAIL' if failures else 'PASS'}: worktree-ledger selftest, {len(failures)} failure(s)")
    return 1 if failures else 0


# --- main ------------------------------------------------------------------------------------------

def default_repo() -> str:
    r = git(os.getcwd(), "rev-parse", "--show-toplevel")
    if r.returncode == 0 and r.stdout.strip():
        return r.stdout.strip()
    return str(Path(__file__).resolve().parents[1])


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--repo", default=None, help="any checkout of the repository (default: this one)")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--prune", action="store_true", help="remove the `remove` worktrees")
    ap.add_argument("--dry-run", action="store_true", help="with --prune: say what would go")
    ap.add_argument("--no-fetch", action="store_true")
    ap.add_argument("--no-gh", action="store_true", help="skip the merged-PR lookup")
    ap.add_argument("--jobs", type=int, default=8)
    ap.add_argument("--record", metavar="PATH", help="record what a worktree is for")
    ap.add_argument("--purpose", default="")
    ap.add_argument("--context", action="store_true", help="the SessionStart line, from the cache")
    ap.add_argument("--refresh", action="store_true", help="take an inventory into the cache, quietly")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args(argv)

    if a.selftest:
        return selftest()
    repo = a.repo or default_repo()

    if a.context:
        try:
            common = common_dir(repo)
            print(context_line(common, time.time()))
            spawn_refresh(repo, common)
        except BaseException:  # a hook never fails the session
            pass
        return 0

    if a.record:
        common = common_dir(repo)
        path = os.path.abspath(a.record)
        records = load_records(common)
        records[path] = {"purpose": a.purpose, "recorded_at": time.time()}
        save_records(common, records)
        print(f"recorded {path}: {a.purpose}")
        return 0

    ctx, warnings = build_context(repo, fetch=not a.no_fetch, use_gh=not a.no_gh)
    entries = inventory(ctx, jobs=a.jobs)
    if not a.dry_run:
        write_cache(ctx, entries, warnings)
    if a.refresh:
        try:
            (ledger_dir(ctx.common) / "refresh.lock").unlink()
        except OSError:
            pass
        return 0
    for w in warnings:
        print(f"warning: {w}", file=sys.stderr)

    if a.prune:
        removed = prune(ctx, entries, dry_run=a.dry_run)
        for r in removed:
            tail = f"; {r.branch_detail}" if r.branch_detail else ""
            print(f"{r.detail}: {r.path} [{r.branch or 'detached'}]{tail}")
        n = sum(1 for r in removed if r.removed)
        print(f"{'would remove' if a.dry_run else 'removed'} {n} of {len(removed)} removable worktree(s)")
        if not a.dry_run:
            ctx2, _ = build_context(repo, fetch=False, use_gh=False)
            ctx2.prs = ctx.prs
            write_cache(ctx2, inventory(ctx2, jobs=a.jobs), warnings)
        return 0

    if a.json:
        print(json.dumps({"main": ctx.main, "warnings": warnings,
                          "entries": [asdict(e) for e in entries]}, indent=1))
    else:
        print(table(entries, ctx.main))
    return 0


if __name__ == "__main__":
    sys.exit(main())
