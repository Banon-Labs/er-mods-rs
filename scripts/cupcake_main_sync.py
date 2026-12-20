#!/usr/bin/env python3
"""Is the local `main` of the repository a tool call starts work in behind origin's `main`?

Read by `.cupcake/signals/main_sync_state.sh` for the PreToolUse guard
`.cupcake/policies/claude/no_work_on_stale_main.rego` (`ER-EFFECTS-NO-WORK-ON-STALE-MAIN`).

Measured event: the main checkout's local `main` sat 55 commits behind origin/main while agents
kept starting work there and in worktrees branched from it. `scripts/after-merge-cleanup.py`
fast-forwards local `main`, but only when a session runs it after merging a PR itself; a PR merged
on GitHub, by the user or by another session, never moved it.

Work-starting tool calls, the ones this reader judges:

    Edit, Write, MultiEdit, NotebookEdit   the repository holding the file
    Agent, Task                            the repository of the event's cwd
    Bash: git worktree add, git checkout -b/-B/--orphan, git switch -c/-C/--orphan,
          git branch <new-name>            the repository of `-C <dir>`, else the event's cwd

A Bash command that also performs the sync (`git pull --ff-only`, `git merge --ff-only`,
`git fetch <remote> main:main`, `after-merge-cleanup.py`) is not judged, so the sync itself and a
sync chained before work stay allowed.

How origin's state is learned: `git ls-remote origin refs/heads/main`, cached per repository for
CACHE_TTL seconds, plus the local `refs/remotes/origin/main`. Measured on this machine against
github.com/Banon-Labs/er-mods-rs: ls-remote 0.371-0.403 s over 5 runs, `git fetch --dry-run`
0.342-0.361 s (and a real fetch writes refs and objects from inside a hook), the local reads
(rev-parse, merge-base --is-ancestor, worktree list) 1-5 ms each. Paying 0.4 s on every Edit is
too much, so the remote answer is cached for 60 s (a failure for 30 s, so an offline machine does
not pay the 3 s timeout on every edit); the local reads run every time, so a sync is seen at once.

Allows (prints nothing) when it cannot measure: not a git repository, no local `main`, no
`origin`, ls-remote failing or timing out, a git read failing.

Prints one line per stale repository:

    `MAINSYNC`<tab>`BEHIND`|`DIVERGED`<tab><repo><tab><behind count or ?><tab><local main><tab><origin main><tab><sync command><tab><what was refused>

    --signal     read the hook event on stdin
    --selftest   build an origin and clones under a temporary directory and check every verdict

CUPCAKE_MAIN_SYNC_OVERRIDE replaces the repository measurement for scripts/test-cupcake-policies.py:
empty means in sync, `behind` or `diverged` a fixed stale state. The classification still runs.
CUPCAKE_MAIN_SYNC_CACHE_DIR, CUPCAKE_MAIN_SYNC_TTL and CUPCAKE_MAIN_SYNC_LSREMOTE_TIMEOUT are for
the selftest.
"""
from __future__ import annotations

import hashlib
import json
import os
import shlex
import subprocess
import sys
import tempfile
import time
from pathlib import Path

BRANCH = "main"
REMOTE = "origin"
CACHE_TTL = 60.0
CACHE_TTL_FAILED = 30.0
LSREMOTE_TIMEOUT = 3.0
GIT_TIMEOUT = 1.5
MAX_DEPTH = 3
MAX_TEXT = 256 * 1024

EDIT_TOOLS = {"edit", "write", "multiedit", "notebookedit"}
AGENT_TOOLS = {"agent", "task"}
# Words that may stand before `git` in a command slot.
PREFIX_WORDS = {"command", "exec", "env", "nohup", "time", "sudo", "builtin"}
# `git branch` options that still create a branch; any other option means list/delete/rename.
BRANCH_CREATE_OPTS = {"-f", "--force", "-t", "--track", "--no-track", "-q", "--quiet",
                      "--recurse-submodules", "--create-reflog"}
PUNCT = set(";&|()<>")


def git_env() -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env["GIT_TERMINAL_PROMPT"] = "0"
    env["GIT_OPTIONAL_LOCKS"] = "0"
    for k in ("GIT_SSH_COMMAND", "GIT_SSH"):
        if k in os.environ:
            env[k] = os.environ[k]
    return env


def git(cwd: str, *args: str) -> subprocess.CompletedProcess[str] | None:
    try:
        return subprocess.run(["git", "-C", cwd, *args], capture_output=True, text=True,
                              stdin=subprocess.DEVNULL, timeout=GIT_TIMEOUT, env=git_env())
    except (OSError, subprocess.SubprocessError):
        return None


def out(r: subprocess.CompletedProcess[str] | None) -> str:
    return r.stdout.strip() if r is not None and r.returncode == 0 else ""


# ---- what the tool call is ------------------------------------------------------------------


def split_words(text: str) -> list[str]:
    lex = shlex.shlex(text, posix=True, punctuation_chars=";&|()<>")
    lex.whitespace_split = True
    lex.commenters = ""
    try:
        return list(lex)
    except ValueError:
        return text.split()


def segments(words: list[str]) -> list[list[str]]:
    segs: list[list[str]] = [[]]
    for w in words:
        if w and set(w) <= PUNCT:
            segs.append([])
        else:
            segs[-1].append(w)
    return [s for s in segs if s]


def git_calls(text: str, depth: int = 0) -> list[tuple[str | None, str, list[str]]]:
    """Every `git` run in a command slot of `text`: (the -C dir or None, subcommand, its args)."""
    calls: list[tuple[str | None, str, list[str]]] = []
    if depth > MAX_DEPTH:
        return calls
    words = split_words(text[:MAX_TEXT])
    for seg in segments(words):
        i = 0
        while i < len(seg) and (seg[i] in PREFIX_WORDS or ("=" in seg[i] and not seg[i].startswith("-"))):
            i += 1
        if i < len(seg) and (seg[i] == "git" or seg[i].endswith("/git")):
            cdir: str | None = None
            j = i + 1
            while j < len(seg) and seg[j].startswith("-"):
                if seg[j] == "-C" and j + 1 < len(seg):
                    cdir = seg[j + 1] if cdir is None else os.path.join(cdir, seg[j + 1])
                    j += 2
                elif seg[j] in ("-c", "--git-dir", "--work-tree", "--namespace") and j + 1 < len(seg):
                    j += 2
                else:
                    j += 1
            if j < len(seg):
                calls.append((cdir, seg[j], seg[j + 1:]))
        # A quoted argument that holds a command (`bash -c '...'`) still runs.
        for w in seg:
            if " " in w and "git" in w:
                calls.extend(git_calls(w, depth + 1))
    return calls


def is_work_start(sub: str, args: list[str]) -> str | None:
    if sub == "worktree" and args[:1] == ["add"]:
        return "git worktree add"
    if sub == "checkout" and any(a in ("-b", "-B", "--orphan") for a in args):
        return "git checkout -b"
    if sub == "switch" and any(a in ("-c", "-C", "--create", "--force-create", "--orphan")
                               or a.startswith(("--create=", "--force-create=")) for a in args):
        return "git switch -c"
    if sub == "branch":
        opts = [a for a in args if a.startswith("-")]
        names = [a for a in args if not a.startswith("-")]
        if names and all(o in BRANCH_CREATE_OPTS or o.startswith("--track=") for o in opts):
            return "git branch <new>"
    return None


def is_sync(sub: str, args: list[str]) -> bool:
    if sub in ("pull", "merge") and "--ff-only" in args:
        return True
    if sub == "fetch":
        return any(not a.startswith("+") and a.endswith((f":{BRANCH}", f":refs/heads/{BRANCH}"))
                   for a in args)
    return False


def targets(event: dict) -> list[tuple[str, str]]:
    """(directory to judge, what the call does) for a work-starting call; empty otherwise."""
    tool = str(event.get("tool_name", "")).lower()
    ti = event.get("tool_input") or {}
    cwd = str(event.get("cwd") or os.getcwd())
    if tool in EDIT_TOOLS:
        path = ti.get("file_path") or ti.get("notebook_path") or ti.get("path")
        if not isinstance(path, str) or not path:
            return []
        p = Path(path) if os.path.isabs(path) else Path(cwd) / path
        d = p.parent
        while not d.is_dir() and d != d.parent:
            d = d.parent
        return [(str(d), f"{event.get('tool_name')} of {path}")]
    if tool in AGENT_TOOLS:
        return [(cwd, f"{event.get('tool_name')} launch")]
    if tool == "bash":
        cmd = ti.get("command")
        if not isinstance(cmd, str):
            return []
        if "after-merge-cleanup.py" in cmd:
            return []
        calls = git_calls(cmd)
        if any(is_sync(sub, args) for _, sub, args in calls):
            return []
        found: list[tuple[str, str]] = []
        for cdir, sub, args in calls:
            what = is_work_start(sub, args)
            if what:
                d = cwd if cdir is None else (cdir if os.path.isabs(cdir) else os.path.join(cwd, cdir))
                if (d, what) not in found:
                    found.append((d, what))
        return found
    return []


# ---- the repository's state -----------------------------------------------------------------


def cache_path(common: str) -> Path:
    root = Path(os.environ.get("CUPCAKE_MAIN_SYNC_CACHE_DIR")
                or Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "cupcake-main-sync")
    return root / (hashlib.sha1(common.encode()).hexdigest()[:16] + ".json")


def remote_oid(repo: str, common: str) -> str | None:
    ttl = float(os.environ.get("CUPCAKE_MAIN_SYNC_TTL", CACHE_TTL))
    cp = cache_path(common)
    try:
        cached = json.loads(cp.read_text())
        age = time.time() - float(cached["ts"])
        if 0 <= age < (ttl if cached.get("oid") else min(ttl, CACHE_TTL_FAILED)):
            return cached.get("oid") or None
    except (OSError, ValueError, KeyError, TypeError):
        pass
    timeout = float(os.environ.get("CUPCAKE_MAIN_SYNC_LSREMOTE_TIMEOUT", LSREMOTE_TIMEOUT))
    # Its own process group, so a transport that hangs (ssh, a credential helper) dies with it
    # instead of outliving the hook.
    text = ""
    try:
        proc = subprocess.Popen(["git", "-C", repo, "ls-remote", "--exit-code", REMOTE,
                                 f"refs/heads/{BRANCH}"], stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, text=True,
                                env=git_env(), start_new_session=True)
        try:
            stdout, _ = proc.communicate(timeout=timeout)
            text = stdout.strip() if proc.returncode == 0 else ""
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, 9)
            except OSError:
                pass
            proc.wait()
    except OSError:
        pass
    oid = text.split("\t")[0] if text else ""
    if len(oid) not in (40, 64):
        oid = ""
    try:
        cp.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=cp.parent, prefix=".tmp-")
        with os.fdopen(fd, "w") as fh:
            json.dump({"ts": time.time(), "oid": oid, "repo": common}, fh)
        os.replace(tmp, cp)
    except OSError:
        pass
    return oid or None


def holder_of_main(repo: str) -> tuple[str | None, str | None]:
    """(the worktree with `main` checked out, the main worktree)."""
    holder = first = None
    path = None
    for line in out(git(repo, "worktree", "list", "--porcelain")).splitlines():
        if line.startswith("worktree "):
            path = line[9:]
            first = first or path
        elif line == f"branch refs/heads/{BRANCH}" and holder is None:
            holder = path
    return holder, first


def sync_command(repo: str) -> tuple[str, str]:
    """(the repository's main worktree, the fast-forward-only command that syncs its `main`)."""
    holder, first = holder_of_main(repo)
    first = first or repo
    if holder:
        return first, f"git -C {shlex.quote(holder)} pull --ff-only {REMOTE} {BRANCH}"
    return first, f"git -C {shlex.quote(first)} fetch {REMOTE} {BRANCH}:{BRANCH}"


def _named(behind: str, local: str, origin: str, top: str) -> tuple[str, str, str, str, str]:
    repo, sync = sync_command(top)
    return repo, behind, local, origin, sync


def state(directory: str) -> tuple[str, str, str, str, str, str] | None:
    """(`BEHIND`|`DIVERGED`, repo, behind count, local, origin, sync command), or None when current or unmeasurable."""
    top = out(git(directory, "rev-parse", "--show-toplevel"))
    common = out(git(directory, "rev-parse", "--path-format=absolute", "--git-common-dir"))
    if not top or not common:
        return None
    override = os.environ.get("CUPCAKE_MAIN_SYNC_OVERRIDE")
    if override is not None:
        kind = override.strip().upper()
        if kind not in ("BEHIND", "DIVERGED"):
            return None
        # Pinned whole, sync command included: CI checks out a detached commit, where no worktree
        # holds `main` and the measured command would be the `fetch` form instead.
        return kind, top, "55", "1" * 12, "2" * 12, f"git -C {shlex.quote(top)} pull --ff-only {REMOTE} {BRANCH}"
    local = out(git(top, "rev-parse", "--verify", "--quiet", f"refs/heads/{BRANCH}"))
    if not local:
        return None
    tracking = out(git(top, "rev-parse", "--verify", "--quiet", f"refs/remotes/{REMOTE}/{BRANCH}"))
    remote = remote_oid(top, common)
    worst = None
    for cand in [c for c in (remote, tracking) if c]:
        if cand == local:
            continue
        r = git(top, "cat-file", "-e", f"{cand}^{{commit}}")
        if r is None:
            continue
        if r.returncode != 0:
            # Not fetched yet: local main cannot contain it.
            verdict = ("BEHIND", "?", cand)
        else:
            anc = git(top, "merge-base", "--is-ancestor", cand, local)
            if anc is None or anc.returncode not in (0, 1):
                continue
            if anc.returncode == 0:
                continue
            back = git(top, "merge-base", "--is-ancestor", local, cand)
            kind = "BEHIND" if back is not None and back.returncode == 0 else "DIVERGED"
            verdict = (kind, out(git(top, "rev-list", "--count", f"{local}..{cand}")) or "?", cand)
        if worst is None or (verdict[0] == "DIVERGED" and worst[0] != "DIVERGED"):
            worst = verdict
        if cand == remote:
            break  # origin's own answer wins over the local tracking ref
    if worst is None:
        return None
    return worst[0], *_named(worst[1], local[:12], worst[2][:12], top)


def signal(event: dict) -> list[str]:
    lines: list[str] = []
    seen: set[str] = set()
    for directory, what in targets(event):
        st = state(directory)
        if st is None or st[1] in seen:
            continue
        seen.add(st[1])
        lines.append("\t".join(["MAINSYNC", *st, what.replace("\t", " ").replace("\n", " ")]))
    return lines


# ---- selftest -------------------------------------------------------------------------------


def selftest() -> int:
    failures: list[str] = []
    env = git_env()

    def run(cwd: Path, *args: str) -> str:
        r = subprocess.run(["git", "-C", str(cwd), *args], capture_output=True, text=True, env=env,
                           stdin=subprocess.DEVNULL, timeout=30)
        if r.returncode != 0:
            raise RuntimeError(f"git {' '.join(args)} in {cwd}: {r.stderr}")
        return r.stdout.strip()

    def check(name: str, event: dict, want: str | None, extra_env: dict[str, str] | None = None) -> list[str]:
        saved = {k: os.environ.get(k) for k in (extra_env or {})}
        os.environ.update(extra_env or {})
        try:
            got = signal(event)
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        kinds = [ln.split("\t")[1] for ln in got]
        ok = (not got) if want is None else (kinds and kinds[0] == want)
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {got or 'nothing'}")
        if not ok:
            failures.append(name)
        return got

    with tempfile.TemporaryDirectory(prefix="cupcake-main-sync-selftest-") as raw:
        tmp = Path(raw)
        os.environ["CUPCAKE_MAIN_SYNC_CACHE_DIR"] = str(tmp / "cache")
        os.environ["CUPCAKE_MAIN_SYNC_TTL"] = "0"
        os.environ.pop("CUPCAKE_MAIN_SYNC_OVERRIDE", None)
        origin = tmp / "origin.git"
        subprocess.run(["git", "init", "-q", "--bare", "-b", BRANCH, str(origin)], check=True, env=env,
                       timeout=30)
        clone, other = tmp / "clone", tmp / "other"
        for c in (clone, other):
            subprocess.run(["git", "clone", "-q", str(origin), str(c)], check=True, env=env,
                           capture_output=True, timeout=30)
            run(c, "config", "user.email", "t@example.invalid")
            run(c, "config", "user.name", "t")
            run(c, "checkout", "-q", "-B", BRANCH)
        (clone / "a.txt").write_text("a\n")
        run(clone, "add", "a.txt")
        run(clone, "commit", "-q", "-m", "a")
        run(clone, "push", "-q", REMOTE, BRANCH)
        run(other, "pull", "-q", REMOTE, BRANCH)
        outside = tmp / "not-a-repo"
        outside.mkdir()

        def edit(path: Path) -> dict:
            return {"tool_name": "Edit", "cwd": str(clone), "tool_input": {"file_path": str(path)}}

        def bash(cmd: str, cwd: Path = clone) -> dict:
            return {"tool_name": "Bash", "cwd": str(cwd), "tool_input": {"command": cmd}}

        check("edit while in sync", edit(clone / "a.txt"), None)

        # origin moves on without this clone: someone merged elsewhere.
        (other / "b.txt").write_text("b\n")
        run(other, "add", "b.txt")
        run(other, "commit", "-q", "-m", "b")
        run(other, "push", "-q", REMOTE, BRANCH)

        got = check("edit after origin moved, not fetched", edit(clone / "a.txt"), "BEHIND")
        if got and got[0].split("\t")[3] != "?":
            failures.append("unfetched count is ?")
        check("write of a new file in a new dir", {"tool_name": "Write", "cwd": str(clone),
              "tool_input": {"file_path": str(clone / "new" / "dir" / "x.rs")}}, "BEHIND")
        check("agent launch from the clone", {"tool_name": "Agent", "cwd": str(clone),
              "tool_input": {"prompt": "x"}}, "BEHIND")
        check("edit outside any repository", edit(outside / "x.txt"), None)
        check("git worktree add", bash("git worktree add ../wt -b feat"), "BEHIND")
        check("git -C clone worktree add from elsewhere",
              bash(f"git -C {clone} worktree add {tmp}/wt2", cwd=outside), "BEHIND")
        check("git worktree add inside bash -c", bash("bash -c 'git worktree add ../wt3'"), "BEHIND")
        check("git checkout -b", bash("git checkout -b feat"), "BEHIND")
        check("git switch -c", bash("git switch -c feat"), "BEHIND")
        check("git branch <new>", bash("git branch feat origin/main"), "BEHIND")
        # A linked worktree shares the one local `main`; the line names the main worktree.
        run(clone, "worktree", "add", "-q", str(tmp / "linked"), "-b", "linked")
        got = check("edit in a linked worktree", edit(tmp / "linked" / "a.txt"), "BEHIND")
        if got and got[0].split("\t")[2] != str(clone):
            failures.append(f"linked worktree names {got[0].split(chr(9))[2]!r}, not the main worktree")
        check("git branch -d is not creation", bash("git branch -d feat"), None)
        check("git branch --list is not creation", bash("git branch --list 'f*'"), None)
        check("git worktree list", bash("git worktree list"), None)
        check("git status", bash("git status && git log -1"), None)
        check("echo naming worktree add", bash("echo git worktree add"), None)
        check("pull --ff-only is the sync", bash("git pull --ff-only origin main"), None)
        check("sync chained before work", bash("git pull --ff-only origin main && git worktree add ../x"), None)
        check("fetch origin main:main is the sync", bash("git fetch origin main:main"), None)
        check("forced fetch refspec is not the sync",
              bash("git fetch origin +main:main && git checkout -b x"), "BEHIND")

        # The tracking ref alone (no network: origin unreachable) still proves behind once fetched.
        run(clone, "fetch", "-q", REMOTE)
        got = check("edit after fetch, before merge", edit(clone / "a.txt"), "BEHIND")
        if got and got[0].split("\t")[3] != "1":
            failures.append("fetched count is 1")
        sync = got[0].split("\t")[6] if got else ""
        if sync != f"git -C {clone} pull --ff-only {REMOTE} {BRANCH}":
            failures.append(f"sync command for a checked-out main: {sync!r}")

        # The printed sync command really syncs.
        r = subprocess.run(shlex.split(sync), capture_output=True, text=True, env=env, timeout=30)
        if r.returncode != 0:
            failures.append(f"sync command failed: {r.stderr}")
        check("edit after running the printed sync", edit(clone / "a.txt"), None)

        # main not checked out anywhere: the ref-only sync.
        run(clone, "checkout", "-q", "-b", "work")
        (other / "c.txt").write_text("c\n")
        run(other, "add", "c.txt")
        run(other, "commit", "-q", "-m", "c")
        run(other, "push", "-q", REMOTE, BRANCH)
        got = check("main not checked out, behind", edit(clone / "a.txt"), "BEHIND")
        sync = got[0].split("\t")[6] if got else ""
        if sync != f"git -C {clone} fetch {REMOTE} {BRANCH}:{BRANCH}":
            failures.append(f"sync command for an unchecked-out main: {sync!r}")
        r = subprocess.run(shlex.split(sync), capture_output=True, text=True, env=env, timeout=30)
        if r.returncode != 0:
            failures.append(f"ref-only sync failed: {r.stderr}")
        check("after the ref-only sync", edit(clone / "a.txt"), None)
        run(clone, "checkout", "-q", BRANCH)

        # Diverged: a local commit on main and a new one on origin.
        (other / "d.txt").write_text("d\n")
        run(other, "add", "d.txt")
        run(other, "commit", "-q", "-m", "d")
        run(other, "push", "-q", REMOTE, BRANCH)
        run(clone, "fetch", "-q", REMOTE)
        (clone / "e.txt").write_text("e\n")
        run(clone, "add", "e.txt")
        run(clone, "commit", "-q", "-m", "e")
        check("diverged main", edit(clone / "a.txt"), "DIVERGED")
        run(clone, "reset", "-q", "--hard", f"{REMOTE}/{BRANCH}")
        check("local main ahead-free and current", edit(clone / "a.txt"), None)

        # Cannot measure: origin unreachable and no tracking ref ahead -> allow.
        run(clone, "remote", "set-url", REMOTE, str(tmp / "gone.git"))
        check("origin unreachable, tracking current", edit(clone / "a.txt"), None)
        # A hung transport is cut at the timeout and allowed.
        run(clone, "remote", "set-url", REMOTE, "ssh://example.invalid/x.git")
        started = time.monotonic()
        check("ls-remote timeout", edit(clone / "a.txt"), None,
              {"GIT_SSH_COMMAND": "sleep 20", "CUPCAKE_MAIN_SYNC_LSREMOTE_TIMEOUT": "1"})
        if time.monotonic() - started > 3:
            failures.append("timeout took longer than 3 s")
        # No origin at all.
        run(clone, "remote", "remove", REMOTE)
        check("no origin remote", edit(clone / "a.txt"), None)

        # The cache: a fresh entry is used without asking origin.
        run(clone, "remote", "add", REMOTE, str(origin))
        common = run(clone, "rev-parse", "--path-format=absolute", "--git-common-dir")
        cp = cache_path(common)
        cp.parent.mkdir(parents=True, exist_ok=True)
        cp.write_text(json.dumps({"ts": time.time(), "oid": "f" * 40}))
        check("cached origin oid is used", edit(clone / "a.txt"), "BEHIND",
              {"CUPCAKE_MAIN_SYNC_TTL": "60"})
        check("expired cache asks origin again", edit(clone / "a.txt"), None,
              {"CUPCAKE_MAIN_SYNC_TTL": "0"})

        # The override, for the policy cases.
        check("override behind", edit(clone / "a.txt"), "BEHIND", {"CUPCAKE_MAIN_SYNC_OVERRIDE": "behind"})
        check("override empty", edit(clone / "a.txt"), None, {"CUPCAKE_MAIN_SYNC_OVERRIDE": ""})
        check("override still classifies", bash("git status"), None, {"CUPCAKE_MAIN_SYNC_OVERRIDE": "behind"})

    print(f"{'FAILED: ' + ', '.join(failures) if failures else 'all selftest checks passed'}")
    return 1 if failures else 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--selftest"]:
        return selftest()
    if argv[:1] == ["--signal"]:
        try:
            event = json.loads(sys.stdin.read() or "{}")
            for line in signal(event if isinstance(event, dict) else {}):
                print(line)
        except Exception:  # noqa: BLE001 -- a signal that errors must allow
            pass
        return 0
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
