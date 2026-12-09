#!/usr/bin/env python3
"""Find pull requests this session opened (or pushed to) whose CI nothing in the session watches.

The instance, from the main session's transcript: it ran

    cd <repo> && git ls-remote origin refs/heads/<branch> && \\
        gh pr create --draft --base main --head <branch> --title "..." --body-file ...

which printed the new PR's URL (`CREATE` and `URL` in the selftest hold the real ones), and then
ended several turns with nothing following that PR's checks. The only background task about the PR
was

    until [ "$(gh pr view <n> --repo <owner>/<repo> --json isDraft -q .isDraft ...)" = false ]; ...

which says when the PR is marked ready and nothing about its checks. CI failed (`stage / policy` and
`stage / product`: CI runs on the merge with main, which the local pre-push suite had not tested),
and the user had to say "its failing CI".

So this module reports each PR the session opened, by a `gh pr create` whose result printed the
PR's URL, that is not known to be merged or closed and has no watcher of its checks since the later
of its creation and the latest push that updated its head branch. A watcher is:

  * a background Bash task or a Monitor whose command `cupcake_ci_running_claim.watched_pr` reads as
    following CI (`gh pr checks [<n>] --watch`, `gh run watch`, an until/while loop polling
    `gh pr checks` / `gh run view|list`), or an until/while loop polling `statusCheckRollup`, or a
    script run (`bash x.sh 725`) whose file polls `statusCheckRollup`, `gh pr checks` or
    `gh run watch` (this session's `merge-when-green.sh`). The PRs it follows are the ones it
    names; naming none (a branch, `$n`, a run id) follows any. A `--repo`/`-R` or a PR URL naming
    another repository does not follow this one;
  * still running, or finished (a completed or failed notification) after that latest push. A
    watcher stopped by TaskStop, killed, or a Monitor that expired did not see the checks end;
  * or a foreground read of the checks (`gh pr checks <n>`, a `statusCheckRollup` query) whose
    result shows them settled: a pass or fail and nothing pending.

A push is a `git push` whose refspec (or, with none, the branch checked out where it ran) is the
PR's head branch. A foreground push counts when its result is not an error; a background one when
its notification says completed. While a background push to the branch still runs the PR is not
reported: its CI has not started, and `no_unwatched_red_stage` covers the push itself.

Merged or closed is read from the transcript only (no network call in a Stop hook): a `gh pr merge
<n>` (not `--auto`) or `gh pr close <n>` whose result is not an error, or a `gh pr view|list|status`
result that says `MERGED` or `CLOSED` for that PR.

Usage:
    python3 scripts/cupcake_pr_ci_watch.py --selftest
    python3 scripts/cupcake_pr_ci_watch.py --transcript <session.jsonl>   # what the signal says
The Stop signal `.cupcake/signals/last_assistant_unwatched_pr_ci.sh` calls `stop_signal`.
"""

from __future__ import annotations

import argparse
import functools
import os
import re
import shlex
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cupcake_turn_scan as scan  # noqa: E402
import cupcake_ci_running_claim as ci  # noqa: E402
from cupcake_red_stage_watch import _GIT_PUSH_RE, _argv, _expand, _pipelines, pushless_globals  # noqa: E402
from cupcake_git_globals import walk as walk_git_globals  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[1]

PR_URL_RE = re.compile(r"https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/pull/(\d+)\b")
GH_PR_CREATE_RE = re.compile(r"\bgh\s+pr\s+create\b([^;&|\n]*)")
GH_PR_MERGE_CLOSE_RE = re.compile(r"\bgh\s+pr\s+(merge|close)\b([^;&|\n]*)")
GH_PR_STATE_READ_RE = re.compile(r"\bgh\s+pr\s+(?:view|list|status)\b")
GH_PR_VIEW_ARG_RE = re.compile(r"\bgh\s+pr\s+view\s+(?:--?\S+\s+\S+\s+)*#?(\d+)\b")
REPO_FLAG_RE = re.compile(r"(?:--repo|-R)(?:=|\s+)['\"]?(?:[^\s/'\"]+/)?([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)")
MERGED_RE = re.compile(r"\b(MERGED|CLOSED)\b")
STATUS_ROLLUP_RE = re.compile(r"\bstatusCheckRollup\b")
SCRIPT_POLLS_RE = re.compile(r"\bstatusCheckRollup\b|\bgh\s+pr\s+checks\b|\bgh\s+run\s+watch\b")
SCRIPT_ARG_RE = re.compile(r"\.(?:sh|bash|py)$")
SETTLED_RE = re.compile(r"\b(?:pass|fail|SUCCESS|FAILURE|COMPLETED)\b")
UNSETTLED_RE = re.compile(
    r"\b(?:pending|PENDING|IN_PROGRESS|in_progress|QUEUED|queued|EXPECTED|WAITING|REQUESTED)\b"
    r"|no checks reported")
# The notification statuses that mean a watcher ran to its end (gh pr checks --watch exits 1 when a
# check fails, which the harness reports as failed).
WATCHED_TO_END = {"completed", "complete", "failed", "error"}


@dataclass
class PullRequest:
    repo: str
    number: str
    branch: str          # head branch, "" when the transcript does not say
    created_at: int      # event index of the gh pr create result
    anchor: int          # the later of created_at and the latest landed push to `branch`
    closed: bool = False
    push_in_flight: bool = False

    @property
    def key(self) -> tuple[str, str]:
        return self.repo, self.number


@dataclass
class Task:
    task_id: str
    command: str
    launched_at: int
    tool_id: str
    is_push: bool = False
    push_branches: tuple[str, ...] = ()
    finished_at: int = -1
    status: str = ""     # "", or the finished status: completed / failed / killed / stopped / expired


@dataclass
class Scan:
    prs: dict[tuple[str, str], PullRequest] = field(default_factory=dict)
    tasks: dict[str, Task] = field(default_factory=dict)
    # Foreground reads of settled checks: (event index, command).
    settled_reads: list[tuple[int, str]] = field(default_factory=list)


# --- reading commands ---------------------------------------------------------------------------

@functools.lru_cache(maxsize=64)
def checked_out_branch(directory: str) -> str:
    """The branch checked out in `directory`, or "" when it cannot be read."""
    if not directory or "$" in directory or not os.path.isdir(directory):
        return ""
    try:
        r = subprocess.run(["git", "-C", directory, "symbolic-ref", "--short", "-q", "HEAD"],
                           capture_output=True, text=True, timeout=3)
    except (OSError, subprocess.SubprocessError):
        return ""
    return r.stdout.strip() if r.returncode == 0 else ""


def _cd_dir(earlier: list[list[tuple[str, str]]]) -> str:
    where = ""
    for pipeline in earlier:
        argv = _argv(pipeline[0][0]) if len(pipeline) == 1 else []
        if len(argv) == 2 and argv[0] == "cd":
            where = os.path.normpath(os.path.join(where or str(REPO_ROOT), _expand(argv[1])))
    return where


_PUSH_VALUE_OPTS = {"-o", "--push-option", "--repo", "--receive-pack", "--exec"}
_PUSH_NO_UPDATE = {"--delete", "-d", "--dry-run", "-n", "--tags", "--all", "--mirror", "--help", "-h",
                   "--prune"}


def push_branches(cmd: str) -> tuple[str, ...]:
    """The branches a `git push` in `cmd` updates; () when it runs no push, or one that updates no
    branch it can name (a deletion, a dry run, --all/--tags)."""
    out: list[str] = []
    pipelines = _pipelines(cmd or "")
    for pi, pipeline in enumerate(pipelines):
        for stage, _ in pipeline:
            m = _GIT_PUSH_RE.match(stage)
            if not m:
                continue
            globals_, args = _argv(m.group(1)), _argv(m.group(2))
            found = walk_git_globals(globals_, 0)
            if pushless_globals(found):
                continue
            where = _cd_dir(pipelines[:pi])
            for option in found.options:
                if option.word == "-C" and option.value is not None:
                    where = os.path.normpath(os.path.join(where or str(REPO_ROOT), _expand(option.value)))
            positional: list[str] = []
            skip = False
            refused = False
            for a in args:
                if skip:
                    skip = False
                    continue
                if a in ("|", "||", ";") or a.startswith(("2>", ">", "&>", "1>")):
                    break
                if a in _PUSH_NO_UPDATE or re.fullmatch(r"-[A-Za-z]*[nd][A-Za-z]*", a):
                    refused = True
                    break
                if a in _PUSH_VALUE_OPTS:
                    skip = True
                    continue
                if a.startswith("-"):
                    continue
                positional.append(a)
            if refused:
                continue
            refspecs = positional[1:]
            if not refspecs:
                branch = checked_out_branch(where or "")
                if branch:
                    out.append(branch)
                continue
            for spec in refspecs:
                spec = spec.lstrip("+")
                src, sep, dst = spec.partition(":")
                name = dst if sep else src
                if not name:
                    continue  # `:branch` deletes it
                if name == "HEAD":
                    name = checked_out_branch(where or "")
                name = re.sub(r"^refs/heads/", "", name)
                if name:
                    out.append(name)
    return tuple(dict.fromkeys(out))


def created_head(cmd: str) -> str:
    """The head branch a `gh pr create` in `cmd` names (`--head`/`-H`), else the branch checked out
    in the directory an earlier `cd` moved to; "" when neither says."""
    pipelines = _pipelines(cmd or "")
    for pi, pipeline in enumerate(pipelines):
        for stage, _ in pipeline:
            m = GH_PR_CREATE_RE.search(stage)
            if not m:
                continue
            args = _argv(m.group(1))
            for i, a in enumerate(args):
                if a in ("--head", "-H") and i + 1 < len(args):
                    return args[i + 1].split(":")[-1]
                if a.startswith("--head="):
                    return a.split("=", 1)[1].split(":")[-1]
            return checked_out_branch(_cd_dir(pipelines[:pi]))
    return ""


def named_repos(cmd: str) -> set[str]:
    """Repositories a command names with `--repo`/`-R` or a PR URL, as owner/repo."""
    repos = {m.group(1).lower() for m in REPO_FLAG_RE.finditer(cmd or "")}
    repos |= {m.group(1).lower() for m in PR_URL_RE.finditer(cmd or "")}
    return repos


def _script_watch(cmd: str) -> tuple[bool, frozenset[str] | None]:
    """A script run whose file polls the checks: (True, the PR numbers the command names, or None)."""
    for pipeline in _pipelines(cmd or ""):
        for stage, _ in pipeline:
            argv = _argv(stage)
            for a in argv[:3]:
                if not SCRIPT_ARG_RE.search(a):
                    continue
                path = Path(_expand(a))
                if not path.is_absolute():
                    path = REPO_ROOT / path
                polls = "merge-when-green" in path.name
                if not polls:
                    try:
                        polls = bool(SCRIPT_POLLS_RE.search(path.read_text(encoding="utf-8", errors="replace")))
                    except OSError:
                        polls = False
                if polls:
                    numbers = frozenset(x.lstrip("#") for x in argv if re.fullmatch(r"#?\d{1,7}", x))
                    return True, numbers or None
    return False, None


def watched_prs(cmd: str) -> tuple[bool, frozenset[str] | None]:
    """(follows a PR's checks, the PR numbers it follows or None for any) for a background command."""
    ok, prs = ci.watched_pr(cmd)
    if ok:
        return ok, prs
    if not cmd or re.search(r"kitty-tail-(?:task|push|agent)\.py\b", cmd):
        return False, None
    if ci.LOOP_RE.search(cmd) and STATUS_ROLLUP_RE.search(cmd):
        numbers = frozenset(m.group(1) for m in GH_PR_VIEW_ARG_RE.finditer(cmd))
        return True, numbers or None
    return _script_watch(cmd)


def follows_pr(cmd: str, pr: PullRequest) -> bool:
    ok, prs = watched_prs(cmd)
    if not ok:
        return False
    repos = named_repos(cmd)
    if repos and pr.repo.lower() not in repos:
        return False
    return prs is None or pr.number in prs


def settled_read_covers(cmd: str, pr: PullRequest) -> bool:
    """A foreground `gh pr checks` / statusCheckRollup read naming this PR (or none)."""
    repos = named_repos(cmd)
    if repos and pr.repo.lower() not in repos:
        return False
    named: set[str] = set()
    for m in ci.GH_PR_CHECKS_RE.finditer(cmd):
        _, n = ci.checks_invocation(m.group(1))
        if n:
            named.add(n)
    named |= {m.group(1) for m in GH_PR_VIEW_ARG_RE.finditer(cmd)}
    return not named or pr.number in named


FOR_LOOP_RE = re.compile(r"\bfor\s+([A-Za-z_][A-Za-z0-9_]*)\s+in\s+((?:#?\d{1,7}(?:\s+|(?=;)))+);?\s*do\b")


def closed_in_read(cmd: str, text: str) -> set[str]:
    """The PR numbers a `gh pr view|list|status` result says are `MERGED` or `CLOSED`.

    One `gh pr view <n>`: any MERGED/CLOSED in its result. A `for n in 715 716; do gh pr view $n
    ...; done` whose result has one line per number (for example `CLOSED null null` then `MERGED
    2026-12-07T05:06:46Z ...`, no number on either): line k is number k. Otherwise a line that
    names the number and says MERGED or CLOSED."""
    viewed = {m.group(1) for m in GH_PR_VIEW_ARG_RE.finditer(cmd)}
    if len(viewed) == 1 and not FOR_LOOP_RE.search(cmd):
        return viewed
    lines = [ln for ln in text.splitlines() if ln.strip() and not ln.startswith("[exited with code")]
    out: set[str] = set()
    loop = FOR_LOOP_RE.search(cmd)
    if loop and re.search(r"\bgh\s+pr\s+view\s+[\"']?\$\{?%s\b" % loop.group(1), cmd):
        numbers = [n.lstrip("#") for n in loop.group(2).split()]
        if len(lines) == len(numbers):
            return {n for n, ln in zip(numbers, lines) if MERGED_RE.search(ln)}
    for ln in lines:
        if MERGED_RE.search(ln):
            out |= set(re.findall(r"(?<![\d.])(\d{1,7})\b", ln))
    return out


# --- the transcript walk ------------------------------------------------------------------------

def _notifications(ev: dict) -> list[tuple[str, str, str, bool]]:
    """(tool_use_id, task_id, status, monitor ended) for each task notification the event carries."""
    out = []
    for text in scan._notification_carriers(ev):
        for m in scan.TASK_NOTIFICATION_BLOCK_RE.finditer(text):
            body = m.group(1)
            tool_id = scan.TASK_TOOL_USE_ID_RE.search(body)
            task_id = scan.TASK_ID_RE.search(body)
            status = scan.TASK_STATUS_RE.search(body)
            out.append((tool_id.group(1) if tool_id else "", task_id.group(1) if task_id else "",
                        status.group(1).lower() if status else "",
                        bool(scan.MONITOR_END_EVENT_RE.search(body))))
    return out


def walk(events: list[dict]) -> Scan:
    s = Scan()
    uses: dict[str, tuple[str, dict, int]] = {}
    tool_to_task: dict[str, str] = {}
    landed: list[tuple[int, str]] = []   # (event index, branch) of every push that landed

    def finish(task: Task | None, index: int, status: str) -> None:
        if task is None or task.finished_at >= 0:
            return
        task.finished_at, task.status = index, status
        if task.is_push and status in ("completed", "complete"):
            landed.extend((index, b) for b in task.push_branches)

    for index, ev in enumerate(events):
        for tool_id, task_id, status, monitor_end in _notifications(ev):
            task = s.tasks.get(task_id) or s.tasks.get(tool_to_task.get(tool_id, ""))
            if monitor_end:
                finish(task, index, "expired")
            elif status in scan.FINISHED_STATUSES:
                finish(task, index, status)
        attachment = ev.get("attachment")
        if isinstance(attachment, dict) and attachment.get("type") == "task_status":
            status = str(attachment.get("status") or "").lower()
            if status in scan.FINISHED_STATUSES:
                finish(s.tasks.get(str(attachment.get("taskId") or "")), index, status)

        msg = ev.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                name = block.get("name") or ""
                inp = block.get("input") if isinstance(block.get("input"), dict) else {}
                if name in ("Bash", "Monitor"):
                    uses[block.get("id") or ""] = (name, inp, index)
                elif name in scan.STOP_TOOLS:
                    finish(s.tasks.get(str(inp.get("task_id") or inp.get("shell_id") or "")), index, "stopped")
                continue
            if block.get("type") != "tool_result":
                continue
            uid = block.get("tool_use_id") or ""
            if uid not in uses:
                continue
            name, inp, at = uses.pop(uid)
            if block.get("is_error"):
                continue  # refused by a hook, or a command that failed: nothing it ran counts
            cmd = inp.get("command") if isinstance(inp.get("command"), str) else ""
            text = scan._result_text(block)
            launch = scan.RUNNING_TASK_LAUNCH_RE.search(text)
            if launch:
                tid = launch.group(1) or launch.group(2)
                branches = push_branches(cmd) if name == "Bash" else ()
                s.tasks[tid] = Task(tid, cmd, at, uid, bool(branches), branches)
                tool_to_task[uid] = tid
                continue
            if name != "Bash":
                continue
            # A foreground command that returned.
            if GH_PR_CREATE_RE.search(cmd):
                head = created_head(cmd)
                for m in PR_URL_RE.finditer(text):
                    key = (m.group(1), m.group(2))
                    s.prs[key] = PullRequest(m.group(1), m.group(2), head, index, index)
            for branch in push_branches(cmd):
                landed.append((index, branch))
            for m in GH_PR_MERGE_CLOSE_RE.finditer(cmd):
                if m.group(1) == "merge" and re.search(r"--auto\b", m.group(2)):
                    continue
                _, n = ci.checks_invocation(m.group(2))
                for pr in s.prs.values():
                    if n == pr.number and (not named_repos(cmd) or pr.repo.lower() in named_repos(cmd)):
                        pr.closed = True
            if GH_PR_STATE_READ_RE.search(cmd) and MERGED_RE.search(text):
                for number in closed_in_read(cmd, text):
                    for pr in s.prs.values():
                        if pr.number == number and (not named_repos(cmd) or pr.repo.lower() in named_repos(cmd)):
                            pr.closed = True
            if (ci.GH_PR_CHECKS_RE.search(cmd) or STATUS_ROLLUP_RE.search(cmd)) \
                    and SETTLED_RE.search(text) and not UNSETTLED_RE.search(text):
                s.settled_reads.append((index, cmd))

    for pr in s.prs.values():
        if not pr.branch:
            continue
        for index, branch in landed:
            if branch == pr.branch and index > pr.anchor:
                pr.anchor = index
        pr.push_in_flight = any(t.is_push and t.finished_at < 0 and pr.branch in t.push_branches
                                and t.launched_at > pr.created_at for t in s.tasks.values())
    return s


def watched(pr: PullRequest, s: Scan) -> bool:
    for task in s.tasks.values():
        if task.is_push or task.launched_at < pr.created_at or not follows_pr(task.command, pr):
            continue
        if task.finished_at < 0:
            return True  # still running
        if task.status in WATCHED_TO_END and task.finished_at > pr.anchor:
            return True
    return any(at > pr.anchor and settled_read_covers(cmd, pr) for at, cmd in s.settled_reads)


def finished_ci_watchers(events: list[dict], prs: set[str]) -> list[str]:
    """Task ids, in launch order, of background watchers of `prs`' checks (any PR when `prs` is
    empty, as `ci.follows` reads it) that ran to their end in this session. The
    `last_assistant_ci_running_claim` signal names them in its halt: a "CI is still running" claim
    made after one of them ended is usually a stale read of a run that already settled."""
    return [t.task_id for t in sorted(walk(events).tasks.values(), key=lambda t: t.launched_at)
            if not t.is_push and t.status in WATCHED_TO_END and ci.follows(t.command, prs)]


def unwatched_prs(events: list[dict]) -> list[PullRequest]:
    s = walk(events)
    return [pr for pr in sorted(s.prs.values(), key=lambda p: p.created_at)
            if not pr.closed and not pr.push_in_flight and not watched(pr, s)]


def describe(pr: PullRequest) -> str:
    since = "since the latest push to %s" % pr.branch if pr.anchor > pr.created_at else "since it was opened"
    head = ", head %s" % pr.branch if pr.branch else ""
    return ("PR #%s (https://github.com/%s/pull/%s%s): nothing has watched its checks %s => run with "
            "run_in_background: true `gh pr checks %s --watch --repo %s`, then "
            "`python3 scripts/kitty-tail-task.py --split --title 'CI: PR #%s' --file <its output file>`"
            % (pr.number, pr.repo, pr.number, head, since, pr.number, pr.repo, pr.number))


def signal_line(events: list[dict]) -> str:
    found = unwatched_prs(events)
    if not found:
        return ""
    return ("UNWATCHEDPRCI:" + "; ".join(describe(pr) for pr in found))[:1800]


# --- selftest ---------------------------------------------------------------------------------

def _ev(role: str, *blocks) -> dict:
    return {"type": role, "message": {"role": role, "content": list(blocks)}}


def _use(tid: str, name: str, **inp) -> dict:
    return {"type": "tool_use", "id": tid, "name": name, "input": inp}


def _res(tid: str, text: str, is_error: bool = False) -> dict:
    block = {"type": "tool_result", "tool_use_id": tid, "content": text}
    if is_error:
        block["is_error"] = True
    return block


def _notify(task: str, status: str = "completed", body: str = "") -> dict:
    return _ev("user", {"type": "text", "text": (
        "<task-notification><task-id>%s</task-id><status>%s</status>%s</task-notification>"
        % (task, status, body))})


URL = "https://github.com/Banon-Labs/er-mods-rs/pull/725"
# Verbatim from the session transcript, the title and body file shortened.
CREATE = ("cd /home/banon/projects/er-mods-rs && git ls-remote origin refs/heads/refactor/test-kits && "
          "gh pr create --draft --base main --head refactor/test-kits --title \"refactor(scripts): shared "
          "test kits\" --body-file /tmp/x/tests.md")
DRAFT_POLL = ("until [ \"$(gh pr view 725 --repo Banon-Labs/er-mods-rs --json isDraft -q .isDraft "
              "2>/dev/null)\" = false ]; do sleep 60; done; echo \"PR 725 ready\"")
PUSH = "git -C /home/banon/projects/er-mods-rs/.worktrees/w2-test-kits push -u origin refactor/test-kits"


def _created(extra: list[dict] | None = None) -> list[dict]:
    return [
        _ev("user", {"type": "text", "text": "open the PR"}),
        _ev("assistant", _use("tu_c", "Bash", command=CREATE)),
        _ev("user", _res("tu_c", "fb8bb4154fe518a13fdef295aba9a0d71a7a3d90\trefs/heads/refactor/test-kits\n" + URL)),
    ] + (extra or [])


def _bg(tid: str, task: str, command: str, name: str = "Bash") -> list[dict]:
    if name == "Monitor":
        ack = "Monitor started (task %s, expires in 30m unless the source ends first)." % task
        use = _use(tid, "Monitor", command=command, description="ci", timeout_ms=1800000)
    else:
        ack = ("Command running in background with ID: %s. Output is being written to: "
               "/tmp/claude-1000/x/tasks/%s.output. You will be notified when it completes." % (task, task))
        use = _use(tid, "Bash", command=command, run_in_background=True)
    return [_ev("assistant", use), _ev("user", _res(tid, ack))]


def _fg(tid: str, command: str, result: str, is_error: bool = False) -> list[dict]:
    return [_ev("assistant", _use(tid, "Bash", command=command)), _ev("user", _res(tid, result, is_error))]


def selftest() -> int:
    failures = []
    count = [0]

    def check(name, got, want):
        count[0] += 1
        if got != want:
            failures.append("%s: got %r want %r" % (name, got, want))

    def ids(evs):
        return [pr.number for pr in unwatched_prs(evs)]

    watch = "gh pr checks 725 --watch --repo Banon-Labs/er-mods-rs"
    check("the instance: PR created, only an isDraft poll runs", ids(_created(_bg("tu_d", "bd1", DRAFT_POLL))),
          ["725"])
    line = signal_line(_created())
    check("the line names the PR, its URL and the watch command",
          all(x in line for x in ("UNWATCHEDPRCI:", "PR #725", URL, "gh pr checks 725 --watch --repo "
                                  "Banon-Labs/er-mods-rs", "kitty-tail-task.py --split --title 'CI: PR #725'")),
          True)
    check("the head branch comes from --head", walk(_created()).prs[("Banon-Labs/er-mods-rs", "725")].branch,
          "refactor/test-kits")
    check("a background gh pr checks --watch clears it", ids(_created(_bg("tu_w", "bw1", watch))), [])
    check("a Monitor on gh pr checks --watch clears it", ids(_created(_bg("tu_w", "bw1", watch, "Monitor"))), [])
    check("gh run watch clears it", ids(_created(_bg("tu_w", "bw1", "gh run watch 123 --exit-status"))), [])
    check("an until-loop polling gh pr checks clears it", ids(_created(_bg(
        "tu_w", "bw1", "until ! gh pr checks 725 | grep -q pending; do sleep 30; done"))), [])
    check("an until-loop polling statusCheckRollup clears it", ids(_created(_bg(
        "tu_w", "bw1", "until [ \"$(gh pr view 725 --json statusCheckRollup -q '[.statusCheckRollup[]"
                       " | select(.status != \"COMPLETED\")] | length')\" = 0 ]; do sleep 30; done"))), [])
    check("a watcher of another PR does not", ids(_created(_bg("tu_w", "bw1", "gh pr checks 724 --watch"))),
          ["725"])
    check("a watcher naming another repository does not", ids(_created(_bg(
        "tu_w", "bw1", "gh pr checks 725 --watch --repo Banon-Labs/cupcake-config"))), ["725"])
    check("a watcher naming no PR follows any", ids(_created(_bg("tu_w", "bw1", "gh pr checks --watch"))), [])
    check("a foreground gh pr checks --watch=false is not a watch", ids(_created(_bg(
        "tu_w", "bw1", "gh pr checks 725 --watch=false"))), ["725"])
    check("a watcher that finished after creation clears it",
          ids(_created(_bg("tu_w", "bw1", watch) + [_notify("bw1", "failed")])), [])
    check("a watcher that was stopped does not",
          ids(_created(_bg("tu_w", "bw1", watch) + [_ev("assistant", _use("tu_s", "TaskStop", task_id="bw1")),
                                                    _ev("user", _res("tu_s", "stopped"))])), ["725"])
    check("a Monitor that expired does not",
          ids(_created(_bg("tu_w", "bm1", watch, "Monitor") + [_notify(
              "bm1", "running", "<event>[Monitor expired after 30m with 0 events delivered.]</event>")])),
          ["725"])
    check("a watcher the hook refused does not", ids(_created([
        _ev("assistant", _use("tu_w", "Bash", command=watch, run_in_background=True)),
        _ev("user", _res("tu_w", "PreToolUse:Bash hook error: refused", True))])), ["725"])

    finished = _created(_bg("tu_w", "bw1", watch) + [_notify("bw1")])
    check("a foreground push after the watcher finished reopens it",
          ids(finished + _fg("tu_p", PUSH, "To github.com:x\n   1a..2b  refactor/test-kits -> refactor/test-kits")),
          ["725"])
    check("... and the line says since the latest push", "since the latest push to refactor/test-kits" in
          signal_line(finished + _fg("tu_p", PUSH, "ok")), True)
    check("a push that failed does not", ids(finished + _fg("tu_p", PUSH, "error: failed to push", True)), [])
    check("a push to another branch does not",
          ids(finished + _fg("tu_p", "git push origin fix/other", "ok")), [])
    bg_push = finished + _bg("tu_p", "bp1", PUSH)
    check("while a background push to the branch runs, the PR waits for it", ids(bg_push), [])
    check("once it completes, a watcher is needed again", ids(bg_push + [_notify("bp1")]), ["725"])
    check("a background push that failed changes nothing", ids(bg_push + [_notify("bp1", "failed")]), [])
    check("a watcher started after the landed push clears it",
          ids(bg_push + [_notify("bp1")] + _bg("tu_w2", "bw2", watch)), [])
    check("a watcher still running from before the push still counts",
          ids(_created(_bg("tu_w", "bw1", watch) + _fg("tu_p", PUSH, "ok"))), [])

    check("gh pr merge closes it", ids(_created(_fg("tu_m", "gh pr merge 725 --repo Banon-Labs/er-mods-rs --merge",
                                                    "Merged pull request #725"))), [])
    check("gh pr merge --auto does not", ids(_created(_fg("tu_m", "gh pr merge 725 --auto --merge", "auto"))),
          ["725"])
    check("gh pr close closes it", ids(_created(_fg("tu_m", "gh pr close 725", "Closed pull request #725"))), [])
    check("a merge that failed does not", ids(_created(_fg("tu_m", "gh pr merge 725", "not mergeable", True))),
          ["725"])
    check("gh pr view saying MERGED closes it", ids(_created(_fg(
        "tu_v", "gh pr view 725 --repo Banon-Labs/er-mods-rs --json state -q .state", "MERGED"))), [])
    check("a loop of gh pr view lines closes the one marked MERGED", ids(_created(_fg(
        "tu_v", "for n in 724 725; do gh pr view $n --json state -q .state; done",
        "724 OPEN\n725 MERGED"))), [])
    check("... and not the one still OPEN", ids(_created(_fg(
        "tu_v", "for n in 725 726; do gh pr view $n --json state -q .state; done", "725 OPEN\n726 MERGED"))),
          ["725"])

    # Verbatim from the session transcript, with 725 in place of 716: one line per loop item and
    # no number on either line.
    check("a for-loop of gh pr view maps its lines to its numbers", ids(_created(_fg(
        "tu_v", "for n in 715 725; do gh pr view $n --json state,mergedAt,mergedBy -q "
        "'\"\\(.state) \\(.mergedAt) \\(.mergedBy.login)\"'; done",
        "CLOSED null null\nMERGED 2026-12-07T05:06:46Z chozandrias76"))), [])
    check("... and a line that is OPEN leaves its PR open", ids(_created(_fg(
        "tu_v", "for n in 725 715; do gh pr view $n --json state -q .state; done", "OPEN\nCLOSED"))), ["725"])
    check("a foreground read of settled checks clears it", ids(_created(_fg(
        "tu_r", "gh pr checks 725", "stage / policy\tfail\t3m\thttps://x\nstage / lint\tpass\t2m\thttps://y"))),
          [])
    check("a foreground read with checks pending does not", ids(_created(_fg(
        "tu_r", "gh pr checks 725", "stage / policy\tpending\t0\thttps://x\nstage / lint\tpass\t2m\thttps://y"))),
          ["725"])
    check("a read reporting no checks yet does not", ids(_created(_fg(
        "tu_r", "gh pr checks 725", "no checks reported on the 'refactor/test-kits' branch"))), ["725"])
    check("a settled read of another PR does not", ids(_created(_fg(
        "tu_r", "gh pr checks 724", "stage / lint\tpass\t2m\thttps://y"))), ["725"])

    check("a refused gh pr create opens nothing", ids([
        _ev("assistant", _use("tu_c", "Bash", command=CREATE)),
        _ev("user", _res("tu_c", "PreToolUse:Bash hook error: attribution " + URL, True))]), [])
    check("a gh pr view printing a URL opens nothing", ids(_fg("tu_v", "gh pr view 725 --json url -q .url", URL)),
          [])
    check("two PRs: only the unwatched one is reported", ids(
        _created(_fg("tu_c2", "gh pr create --draft --head fix/b --title x --body-file y",
                     "https://github.com/Banon-Labs/er-mods-rs/pull/726") + _bg("tu_w", "bw1",
                                                                                "gh pr checks 726 --watch"))),
          ["725"])

    with __import__("tempfile").TemporaryDirectory() as tmp:
        script = Path(tmp, "merge-when-green.sh")
        script.write_text("#!/usr/bin/env bash\nfor n in \"$@\"; do gh pr view \"$n\" --json "
                          "statusCheckRollup; done\n", encoding="utf-8")
        other = Path(tmp, "poll.sh")
        other.write_text("#!/usr/bin/env bash\ngh pr view \"$1\" --json statusCheckRollup\n", encoding="utf-8")
        plain = Path(tmp, "draft.sh")
        plain.write_text("#!/usr/bin/env bash\ngh pr view \"$1\" --json isDraft\n", encoding="utf-8")
        check("this session's merge-when-green script naming the PR clears it",
              ids(_created(_bg("tu_w", "bw1", "bash %s 725" % script))), [])
        check("... naming another PR does not", ids(_created(_bg("tu_w", "bw1", "bash %s 720" % script))), ["725"])
        check("a script whose file polls statusCheckRollup clears it",
              ids(_created(_bg("tu_w", "bw1", "bash %s 725" % other))), [])
        check("a script polling only isDraft does not",
              ids(_created(_bg("tu_w", "bw1", "bash %s 725" % plain))), ["725"])

    check("push refspec src:dst names dst", push_branches("git push origin HEAD~1:refs/heads/fix/x"), ("fix/x",))
    check("push --delete names nothing", push_branches("git push origin --delete fix/x"), ())
    check("push -n names nothing", push_branches("git push -n origin fix/x"), ())
    check("push with a force flag", push_branches("git push --force-with-lease origin +fix/x"), ("fix/x",))
    check("push piped to tail", push_branches("git push origin fix/x 2>&1 | tail -3"), ("fix/x",))
    check("a bare push in this checkout names its branch",
          push_branches("git -C %s push" % shlex.quote(str(REPO_ROOT))) == (checked_out_branch(str(REPO_ROOT)),)
          or not checked_out_branch(str(REPO_ROOT)), True)
    check("echoed push is no push", push_branches("echo git push origin fix/x"), ())
    check("repeated -C still name the branch", push_branches("git -C /a -C b push origin fix/x"), ("fix/x",))
    check("a bare push under repeated -C names the branch of the dir they resolve to",
          push_branches("git -C %s -C %s push" % (shlex.quote(str(REPO_ROOT.parent)), shlex.quote(REPO_ROOT.name)))
          == (checked_out_branch(str(REPO_ROOT)),) or not checked_out_branch(str(REPO_ROOT)), True)
    # git refuses `-C<dir>` ("unknown option", exit 129) and pushes nothing; it used to name the branch.
    check("a joined -C<dir> pushes nothing", push_branches("git -C/a push origin fix/x"), ())
    check("repeated joined -C<dir> push nothing", push_branches("git -C/a -Cb push origin fix/x"), ())
    finished = _bg("tu_w", "bw1", watch) + [_notify("bw1")]
    check("a watcher that ran to its end is a finished CI watcher",
          finished_ci_watchers(_created(finished), {"725"}), ["bw1"])
    check("it is not one for another PR", finished_ci_watchers(_created(finished), {"724"}), [])
    check("a still-running watcher is not finished", finished_ci_watchers(_created(_bg("tu_w", "bw1", watch)),
                                                                          {"725"}), [])
    check("a stopped watcher did not see the checks end", finished_ci_watchers(
        _created(_bg("tu_w", "bw1", watch) + [_notify("bw1", "killed")]), {"725"}), [])
    check("an isDraft poll that finished is no CI watcher", finished_ci_watchers(
        _created(_bg("tu_d", "bd1", DRAFT_POLL) + [_notify("bd1")]), {"725"}), [])
    check("gh pr create -H", created_head("gh pr create -H owner:fix/y --title t"), "fix/y")

    for f in failures:
        print("FAIL " + f, file=sys.stderr)
    if failures:
        print("cupcake_pr_ci_watch selftest: %d failure(s)" % len(failures), file=sys.stderr)
        return 1
    print("cupcake_pr_ci_watch selftest: OK (%d checks)" % count[0])
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("--transcript", help="a session transcript to judge instead of the hook event's")
    args = ap.parse_args()
    if args.selftest:
        return selftest()
    path = args.transcript or scan.hook_transcript()
    if not path or not os.path.exists(path):
        return 0
    line = signal_line(scan.load_events(path))
    if line:
        sys.stdout.write(line)
    return 0


def stop_signal(hook) -> None:
    """The `last_assistant_unwatched_pr_ci` signal, run by scripts/cupcake_stop_signal.py."""
    line = signal_line(hook.events)
    if line:
        sys.stdout.write(line)


if __name__ == "__main__":
    sys.exit(main())
