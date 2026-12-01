#!/usr/bin/env python3
"""Prove the cupcake hook shim evaluates, still denies, and restores the newline separator.

Why this gate exists
--------------------
Two production defects, both invisible by construction -- a guard that never runs looks
exactly like a guard that allowed you -- so both are asserted here rather than trusted.

1. Permission modes. cupcake 0.5.2 deserializes `permission_mode` into a closed enum and
   exits 1 on anything outside {default, plan, acceptEdits, bypassPermissions}. Claude Code
   shipped an `auto` mode, so on 2026-08-24 every hook in this repo -- PreToolUse and
   PostToolUse included -- failed with

       Error: unknown variant `auto`, expected one of `default`, `plan`, ...

   for a whole session, with every policy in .cupcake/policies silently not running. The
   suite was green throughout, exactly like the 2026-08-22 episode recorded in check.sh. An
   unrecognised permission mode must degrade to "evaluate anyway", never to "evaluate
   nothing".

2. UNQUOTED NEWLINES. `cupcake eval` replaces unquoted newlines with
   spaces before any policy runs, so the second and later lines of a Bash command arrive with
   no separator in front of them and are invisible to every guard that anchors on a shell
   separator class. A two-line command whose first line was harmless and whose second pushed
   to main was allowed in production while `opa test` denied the same text. The shim rewrites
   unquoted newlines to `; ` before cupcake sees them; newlines inside quoted spans, and
   inside a heredoc body a non-shell command reads, are left alone.

What it asserts
---------------
  * for a known mode, the `auto` mode that broke it, and an invented future one: the shim
    exits 0, emits parseable JSON, still denies a denied command, still allows a benign one,
    and keeps stderr quiet (the default `info` level floods ~4KB per event);
  * the exact rewritten command text for the quoting shapes the rewrite turns on, driven
    through the shim's own `--normalize-only` mode so there is one implementation, not two;
  * the decision the real cupcake binary reaches for every separator case, denials and the
    allow-shapes that must not regress alike.

`--table` prints the decision each case gets before the rewrite (the raw event handed
straight to `cupcake eval`, which is what production did until this change) beside the one it
gets after, which is how the fix was measured in the first place. Only the rewrite and the
permission-mode normalisation are removed from the before column: it loads the same policy set
the shim loads, global config included, so a difference in the table is the shim's doing and
nothing else's.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import os
import signal
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
SHIM = REPO / "scripts" / "cupcake-hook.sh"
# `default` is the control, `auto` is the mode that actually broke, and the third is a mode
# that does not exist -- the point is that the next unknown mode must not repeat this.
MODES = ["default", "auto", "some-future-mode"]
DENIED_COMMAND = "git push origin main"
ALLOWED_COMMAND = "echo hello"
# stderr is not required to be empty (a real warning should still surface), but the `info`
# flood is ~4KB per event and must not come back.
MAX_STDERR_BYTES = 512

ON_MAIN = {"CUPCAKE_CURRENT_BRANCH_OVERRIDE": "main"}


def signal_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    """Pin the live signals so a case's verdict depends on its command, not on this checkout.

    Without the pins, `current_branch` reads whatever branch the agent happens to be on and
    `origin_main_oids` runs `git ls-remote` over the network on every single evaluation.
    """
    env = {
        **os.environ,
        "CUPCAKE_CURRENT_BRANCH_OVERRIDE": "feature/hook-shim-regression",
        "CUPCAKE_WORKTREE_BRANCHES_OVERRIDE": "",
        "CUPCAKE_ORIGIN_MAIN_OIDS_OVERRIDE": ("a" * 40) + " " + ("a" * 40),
    }
    env.update(extra or {})
    return env


def event(command: str, mode: str = "default") -> dict:
    return {
        "session_id": "shim-test",
        "transcript_path": "/tmp/does-not-exist.jsonl",
        "cwd": str(REPO),
        "hook_event_name": "PreToolUse",
        "permission_mode": mode,
        "tool_name": "Bash",
        "tool_input": {"command": command},
    }


# How long one evaluation may go without the process tree either running or wanting to run.
#
# A plain `timeout=25` measured the wrong thing. check.sh puts itself under SCHED_IDLE and idle
# I/O (scripts/lib/cpu-courtesy.sh), so while anything at normal priority keeps the cores busy
# -- a sweep, a build, the desktop -- this test's children get next to no CPU at all. An
# evaluation that costs 0.6s of CPU then takes longer than 25s of wall time, and the step died
# with `TimeoutExpired` on a shim that was never hung. Measured 2026-10-08: with 16 busy loops
# at nice 0 and this script under `chrt -i 0 nice -n 10 ionice -c 3`, the first evaluation
# timed out after 25s; idle, the same evaluation takes 0.6s. That is how the policy stage of a
# multi-branch pre-push went red on 7cbe98b3 and green on every other tip with the same file.
#
# So a window that expires is only a hang when the tree also did not want the CPU: no member
# thread runnable, and almost no CPU consumed in the window. A starved tree has a runnable
# (`R`) thread and is given another window; a tree blocked on a lock or a pipe is asleep and is killed; a tree
# spinning in a loop burns CPU and is killed. MAX_STARVED_WINDOWS bounds the waiting.
EVAL_WINDOW_SECONDS = 25
MAX_STARVED_WINDOWS = 12
# Below this much CPU in a full window, the tree was not doing work of its own.
STARVED_CPU_SECONDS = 2.0
CLOCK_TICKS = os.sysconf("SC_CLK_TCK")


def _proc_stat(pid: int) -> list[str] | None:
    """`/proc/<pid>/stat` fields after the command name, or None once the process is gone."""
    try:
        raw = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return None
    # The command name is parenthesised and may itself contain spaces or parentheses.
    return raw[raw.rindex(")") + 2 :].split()


def _tree(root: int) -> dict[int, list[str]]:
    """Stat fields of `root` and every live descendant, by pid."""
    parent_of: dict[int, int] = {}
    stats: dict[int, list[str]] = {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        fields = _proc_stat(int(entry.name))
        if fields is None:
            continue
        stats[int(entry.name)] = fields
        parent_of[int(entry.name)] = int(fields[1])
    members = {root} if root in stats else set()
    grew = True
    while grew:
        grew = False
        for pid, ppid in parent_of.items():
            if ppid in members and pid not in members:
                members.add(pid)
                grew = True
    return {pid: stats[pid] for pid in members}


def _wants_cpu(pid: int) -> bool:
    """Whether any thread of pid is runnable (`R`) or in uninterruptible I/O (`D`).

    Per thread, not per process: cupcake's main thread sleeps on a futex while its workers do
    the evaluation, so the process line alone reads `S` for a tree that is starved. `D` counts
    because the step also runs under idle I/O priority, where waiting for the disk is starvation
    too.
    """
    try:
        tasks = list(Path(f"/proc/{pid}/task").iterdir())
    except OSError:
        return False
    for task in tasks:
        try:
            raw = (task / "stat").read_text()
        except OSError:
            continue
        if raw[raw.rindex(")") + 2 :].split()[0] in ("R", "D"):
            return True
    return False


def _tree_cpu_seconds(tree: dict[int, list[str]]) -> float:
    # utime, stime, and the reaped children's cutime, cstime: fields 14-17 of stat, which are
    # 11-14 once the pid and command name are stripped.
    return sum(sum(int(f) for f in fields[11:15]) for fields in tree.values()) / CLOCK_TICKS


def run_bounded(
    argv: list[str], payload: bytes, env: dict[str, str] | None
) -> tuple[int, bytes, bytes]:
    """Run argv on payload; raise TimeoutExpired only for a tree that is hung, not starved."""
    proc = subprocess.Popen(
        argv,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        cwd=str(REPO),
    )
    pending: bytes | None = payload
    cpu_before = 0.0
    for _ in range(MAX_STARVED_WINDOWS):
        try:
            stdout, stderr = proc.communicate(pending, timeout=EVAL_WINDOW_SECONDS)
            return proc.returncode, stdout, stderr
        except subprocess.TimeoutExpired:
            pending = None
            tree = _tree(proc.pid)
            cpu_now = _tree_cpu_seconds(tree)
            runnable = any(_wants_cpu(pid) for pid in tree)
            used = cpu_now - cpu_before
            cpu_before = cpu_now
            if not (runnable and used < STARVED_CPU_SECONDS):
                break
            print(
                f"[test-cupcake-hook-shim] note: an evaluation was runnable but got "
                f"{used:.1f}s of CPU in {EVAL_WINDOW_SECONDS}s -- starved, not hung; waiting",
                file=sys.stderr,
            )
    # The whole tree: cupcake and its signal children hold the output pipes, so killing only the
    # shell would leave communicate() waiting on them.
    for pid in _tree(proc.pid):
        with contextlib.suppress(OSError):
            os.kill(pid, signal.SIGKILL)
    stdout, stderr = proc.communicate()
    raise subprocess.TimeoutExpired(argv, EVAL_WINDOW_SECONDS, stdout, stderr)


def run(mode: str, command: str, env: dict[str, str] | None = None,
        extra_event: dict | None = None) -> tuple[int, str, bytes]:
    payload = {**event(command, mode), **(extra_event or {})}
    code, stdout, stderr = run_bounded(
        ["bash", str(SHIM)],
        json.dumps(payload).encode(),
        env if env is not None else signal_env(),
    )
    return code, stdout.decode("utf-8", "replace"), stderr


def commit_authorized(name: str, command: str, directory: Path) -> tuple[dict, dict[str, str]]:
    """Event fields and env for a conversation whose last typed prompt is `authorize commit`.

    The commit and lint gates (user directive 2026-10-17) read the transcript, so a case about
    some other part of the shim that happens to commit needs a real one. Spends go to a file in
    `directory`, never to this checkout's `.cupcake/state`.
    """
    tool_use_id = f"toolu_shim_{name}"
    entries = [
        {"type": "user", "uuid": f"{name}-prompt", "parentUuid": None, "isSidechain": False,
         "origin": {"kind": "human"}, "promptSource": "typed",
         "message": {"role": "user", "content": "authorize commit"}},
        {"type": "assistant", "uuid": f"{name}-call", "parentUuid": f"{name}-prompt",
         "isSidechain": False, "message": {"role": "assistant", "content": [
             {"type": "tool_use", "id": tool_use_id, "name": "Bash", "input": {"command": command}}]}},
    ]
    path = directory / f"{name}.jsonl"
    path.write_text("".join(json.dumps(e) + "\n" for e in entries), encoding="utf-8")
    return ({"transcript_path": str(path), "tool_use_id": tool_use_id},
            {"CUPCAKE_COMMIT_AUTHORIZATION_STATE": str(directory / "commit-authorizations.jsonl")})


def global_config_root(env: dict[str, str]) -> Path:
    """Where cupcake looks for the global config, resolved exactly the way the shim resolves it.

    `${CUPCAKE_GLOBAL_CONFIG:-${XDG_CONFIG_HOME:-$HOME/.config}/cupcake}`, transcribed from
    cupcake-hook.sh (`:-` treats an empty value as unset, hence the `or` chain).
    """
    override = env.get("CUPCAKE_GLOBAL_CONFIG")
    if override:
        return Path(override)
    xdg = env.get("XDG_CONFIG_HOME")
    base = Path(xdg) if xdg else Path(env.get("HOME") or str(Path.home())) / ".config"
    return base / "cupcake"


def global_config_args(env: dict[str, str]) -> list[str]:
    """The `--global-config` argv the shim would pass -- including passing none of it.

    The argument is a directory, not a file, and getting that wrong is silent. cupcake 0.5.2
    rejects a non-directory (and a missing path) with a DEBUG line and then continues
    project-only without falling back to discovery, so a wrong override loads strictly less
    than no override -- and at `--log-level error` nothing says so. This function used to be a
    hard-coded `REPO/.cupcake/rulebook.yml`, which was exactly that mistake, and it made the
    before column measure a global-less evaluation that no longer corresponds to anything: the
    table then showed the rewrite's effect plus the absence of the global policy set, and
    attributed the sum to the shim.

    The two structural preconditions are the shim's, for the shim's reason: no directory, or no
    `policies/claude` under it, means no global policy can load, and the shim drops the override
    rather than forward a value the engine will discard.
    """
    root = global_config_root(env)
    if not root.is_dir() or not (root / "policies" / "claude").is_dir():
        return []
    return ["--global-config", str(root)]


def run_raw(command: str, env: dict[str, str] | None = None) -> str:
    """The before column: the same evaluation the shim runs, minus the shim.

    No newline rewrite and no permission-mode normalisation -- but the same `--policy-dir` and
    the same `--global-config` (see above), so the only variable between the columns is the
    shim itself.
    """
    resolved_env = env if env is not None else signal_env()
    _, stdout, _ = run_bounded(
        [
            "cupcake",
            "eval",
            "--harness",
            "claude",
            "--log-level",
            "error",
            "--policy-dir",
            str(REPO / ".cupcake"),
            *global_config_args(resolved_env),
        ],
        json.dumps(event(command)).encode(),
        resolved_env,
    )
    return verdict(stdout.decode("utf-8", "replace"))


def verdict(stdout: str) -> str:
    try:
        decision = json.loads(stdout)
    except ValueError:
        return "unparseable"
    specific = decision.get("hookSpecificOutput") or {}
    return specific.get("permissionDecision") or decision.get("decision") or "allow"


def normalized_command(command: str) -> str:
    """The command text the shim would hand cupcake, from the shim's own normaliser."""
    code, stdout, stderr = run_bounded(
        ["bash", str(SHIM), "--normalize-only"], json.dumps(event(command)).encode(), None
    )
    if code != 0:
        raise AssertionError(
            f"--normalize-only exited {code}: {stderr.decode('utf-8', 'replace')[:400]}"
        )
    return json.loads(stdout.decode("utf-8"))["tool_input"]["command"]


@dataclass(frozen=True)
class RewriteCase:
    """An exact-text assertion about the rewrite, with no policy in the way."""

    name: str
    command: str
    expected: str


# The `; ` (semicolon and space) is load-bearing in both halves: `;` is in the anchor class
# every git guard uses, and the space is what commands.has_verb's `(^|\s)verb(\s|$)` needs.
REWRITE_CASES = [
    RewriteCase(
        "plain-two-line",
        "echo hi\ngit push origin main",
        "echo hi; git push origin main",
    ),
    RewriteCase(
        "three-line",
        "echo one\necho two\ngit push origin main",
        "echo one; echo two; git push origin main",
    ),
    RewriteCase(
        "single-line-untouched",
        "git push origin main",
        "git push origin main",
    ),
    # Newlines inside a quoted span are prose, not command boundaries.
    RewriteCase(
        "double-quoted-body-preserved",
        'bd remember --key k "before\ngit push origin main\nafter"',
        'bd remember --key k "before\ngit push origin main\nafter"',
    ),
    RewriteCase(
        "single-quoted-body-preserved",
        "bd remember --key k 'before\ngit push origin main\nafter'",
        "bd remember --key k 'before\ngit push origin main\nafter'",
    ),
    RewriteCase(
        "apostrophe-in-double-quoted-body-preserved",
        'bd remember --key k "it\'s about this:\ngit push origin main\nend"',
        'bd remember --key k "it\'s about this:\ngit push origin main\nend"',
    ),
    # A quoted body followed by more command: the body keeps its newlines, the separator
    # after the closing quote becomes one.
    RewriteCase(
        "quoted-body-then-another-line",
        'bd remember --key k "a\nb"\necho done',
        'bd remember --key k "a\nb"; echo done',
    ),
    # A heredoc a non-shell command reads is data. Its newlines, including the one before
    # the terminator, stay newlines: a `; ` before the terminator is what tells
    # commands.rego's heredoc_resolved the body is a program, so it must not appear here.
    RewriteCase(
        "data-heredoc-preserved",
        "cat > docs/guards.md <<'EOF'\ngit push origin main\nEOF",
        "cat > docs/guards.md <<'EOF'\ngit push origin main\nEOF",
    ),
    RewriteCase(
        "python-heredoc-preserved",
        "python3 - <<'PY'\nimport os\nprint(os.getpid())\nPY",
        "python3 - <<'PY'\nimport os\nprint(os.getpid())\nPY",
    ),
    # ... but text after the terminator is command text again.
    RewriteCase(
        "line-after-data-heredoc-terminator-separated",
        "git commit -F - <<'EOF'\nmessage body\nEOF\ngit push origin main",
        "git commit -F - <<'EOF'\nmessage body\nEOF; git push origin main",
    ),
    # A backtick or `$(` in a data body does not stop the read (2026-10-16). Before, the
    # backtick handed the whole command over unchanged, and the line after the terminator
    # arrived with no separator. Quoted, backslash and bare tags alike: finding the
    # terminator can only add a separator.
    RewriteCase(
        "backtick-in-quoted-heredoc-body-then-line-separated",
        "git commit -F - <<'EOF'\nquote `echo $(date)` here\nEOF\ngit push origin main",
        "git commit -F - <<'EOF'\nquote `echo $(date)` here\nEOF; git push origin main",
    ),
    RewriteCase(
        "backslash-tag-heredoc-then-line-separated",
        "git commit -F - <<\\EOF\nquote `x` here\nEOF\ngit push origin main",
        "git commit -F - <<\\EOF\nquote `x` here\nEOF; git push origin main",
    ),
    RewriteCase(
        "backtick-in-bare-tag-heredoc-body-then-line-separated",
        "cat > f <<EOF\nstamp `date`\nEOF\ngit push origin main",
        "cat > f <<EOF\nstamp `date`\nEOF; git push origin main",
    ),
    # The opener's own line is not body: a substitution there still hands the command over.
    RewriteCase(
        "substitution-on-heredoc-opener-line-passthrough",
        "cat <<'EOF' > `mktemp`\nbody\nEOF\necho two",
        "cat <<'EOF' > `mktemp`\nbody\nEOF\necho two",
    ),
    # A heredoc a shell reads is a program, so its lines are commands.
    RewriteCase(
        "shell-read-heredoc-separated",
        "bash <<'EOF'\ngit push origin main\nEOF",
        "bash <<'EOF'; git push origin main; EOF",
    ),
    # So is one piped to a shell from the opener's line.
    RewriteCase(
        "heredoc-piped-to-a-shell-separated",
        "cat <<'EOF' | bash\ngit push origin main\nEOF",
        "cat <<'EOF' | bash; git push origin main; EOF",
    ),
    # ... wherever the shell stands in the opener, not only directly before `<<`.
    RewriteCase(
        "shell-with-arguments-reads-the-heredoc",
        "bash -s x <<'EOF'\ngit push origin main\nEOF",
        "bash -s x <<'EOF'; git push origin main; EOF",
    ),
    RewriteCase(
        "loop-reads-the-heredoc",
        "while read f; do echo $f; done <<'EOF'\na\nEOF",
        "while read f; do echo $f; done <<'EOF'; a; EOF",
    ),
    # An opener line with more than redirections after the tag: the body is read as a
    # program, so the line's own commands and the body's stay in command position once the
    # engine has collapsed the newlines.
    RewriteCase(
        "opener-line-pipe-reads-the-heredoc",
        "cat <<'EOF' | tee f\ngit push origin main\nEOF",
        "cat <<'EOF' | tee f; git push origin main; EOF",
    ),
    RewriteCase(
        "opener-line-redirect-only-is-data",
        "cat <<'EOF' > f.md 2>&1\ngit push origin main\nEOF",
        "cat <<'EOF' > f.md 2>&1\ngit push origin main\nEOF",
    ),
    # A heredoc that never closes runs to the end of input in bash; read as data it would
    # hide every later line, so its newlines become separators.
    RewriteCase(
        "unterminated-heredoc-separated",
        "cat > f.md <<'EOF'\nbody\ngit push origin main",
        "cat > f.md <<'EOF'; body; git push origin main",
    ),
    # Under a quoted tag a backtick in the body is literal, so it no longer makes the shim
    # pass the whole command through: the line after the terminator is separated.
    RewriteCase(
        "quoted-tag-body-backtick-still-separates-the-next-line",
        "git commit -F - <<'EOF'\nran `cargo check | grep error`\nEOF\ngit push origin main",
        "git commit -F - <<'EOF'\nran `cargo check | grep error`\nEOF; git push origin main",
    ),
    # A trailing backslash joins two lines. It is not a boundary and must not become `;`.
    RewriteCase(
        "line-continuation-preserved",
        "cargo xwin build --release \\\n  --target x86_64-pc-windows-msvc \\\n  -p er-quickload",
        "cargo xwin build --release \\\n  --target x86_64-pc-windows-msvc \\\n  -p er-quickload",
    ),
    # An even number of backslashes is an escaped backslash, not a continuation.
    RewriteCase(
        "escaped-backslash-is-not-a-continuation",
        "echo one\\\\\ngit push origin main",
        "echo one\\\\; git push origin main",
    ),
    # Fail-safe passthroughs. Each keeps today's behaviour rather than guessing: see the
    # residue notes in cupcake-hook.sh.
    RewriteCase(
        "command-substitution-passthrough",
        "run_id=$(date +%s)\necho $run_id",
        "run_id=$(date +%s)\necho $run_id",
    ),
    RewriteCase(
        "unbalanced-quote-passthrough",
        "echo 'unbalanced\necho two",
        "echo 'unbalanced\necho two",
    ),
    RewriteCase(
        "herestring-is-not-a-heredoc",
        'python3 -c "print(1)" <<< "x"\necho two',
        'python3 -c "print(1)" <<< "x"; echo two',
    ),
    RewriteCase(
        "two-heredocs-passthrough",
        "cat <<'A' > x\none\nA\ncat <<'B' > y\ntwo\nB",
        "cat <<'A' > x\none\nA\ncat <<'B' > y\ntwo\nB",
    ),
]


@dataclass(frozen=True)
class DecisionCase:
    """What the real cupcake binary decides for a command, end to end through the shim."""

    name: str
    command: str
    expected: str  # "deny" or "allow"
    why: str
    env: dict[str, str] = field(default_factory=dict)
    # The conversation ends on the user's `authorize commit`, which the commit gate needs before
    # it lets any commit through (user directive 2026-10-17).
    authorize_commit: bool = False


DECISION_CASES = [
    # --- The hole: a separator-less second line ------------------------------
    DecisionCase(
        "deny-two-line-push-main",
        "echo hi\ngit push origin main",
        "deny",
        "line 2 pushes to main; it arrived with no separator and was allowed in production",
    ),
    DecisionCase(
        "deny-three-line-push-main-last",
        "echo one\necho two\ngit push origin main",
        "deny",
        "the push is on the last of three lines",
    ),
    DecisionCase(
        "deny-three-line-push-main-middle",
        "echo one\ngit push origin main\necho two",
        "deny",
        "the push is in the middle, so neither end of the text anchors it",
    ),
    DecisionCase(
        "deny-two-line-push-heads-main-refspec",
        "git status\ngit push origin HEAD:refs/heads/main",
        "deny",
        "a refspec destination on line 2 is the same hole",
    ),
    DecisionCase(
        "deny-two-line-commit-on-main",
        "git add -A\ngit commit -m wip",
        "deny",
        "the commit guard anchors the same way; checked out on main",
        env=ON_MAIN,
    ),
    DecisionCase(
        "deny-shell-read-heredoc-push-main",
        "bash <<'EOF'\ngit push origin main\nEOF",
        "deny",
        "a heredoc a SHELL reads is a program; pinned known-open in test-cupcake-policies.py",
    ),
    DecisionCase(
        "deny-explicit-semicolon-still-denies",
        "echo hi;\ngit push origin main",
        "deny",
        "control: this already denied before the rewrite, and must keep denying",
    ),
    DecisionCase(
        "deny-single-line-push-main",
        "git push origin main",
        "deny",
        "control: the one-line form was never affected",
    ),
    # --- Allow-shapes that must not regress ----------------------------------
    DecisionCase(
        "allow-bd-memory-body-quoting-the-command",
        '$HOME/.local/bin/bd remember --key k "before\ngit push origin main\nafter"',
        "allow",
        "a memory body quoting the guarded command runs nothing",
    ),
    DecisionCase(
        "allow-bd-memory-body-with-an-apostrophe",
        '$HOME/.local/bin/bd remember --key k "it\'s about this:\ngit push origin main\nend"',
        "allow",
        "one apostrophe must not desynchronise the parity read",
    ),
    DecisionCase(
        "allow-heredoc-documenting-the-command",
        "cat > docs/guards.md <<'EOF'\ngit push origin main\nEOF",
        "allow",
        "a doc heredoc is data; this is the shape agents write constantly",
    ),
    DecisionCase(
        "allow-commit-message-naming-the-rule",
        'git commit -m "guard: restore the separator so git push origin main is seen"',
        "allow",
        "naming the rule in a commit message must stay writable",
        authorize_commit=True,
    ),
    DecisionCase(
        "allow-commit-message-with-the-command-on-its-own-line",
        'git commit -m "guard: restore the separator\n\ngit push origin main was invisible\n"',
        "allow",
        "a multi-paragraph commit message is quoted prose end to end",
        authorize_commit=True,
    ),
    DecisionCase(
        "deny-commit-without-authorization",
        'git commit -m "guard: restore the separator so git push origin main is seen"',
        "deny",
        "the same commit with no `authorize commit` from the user (user directive 2026-10-17)",
    ),
    # `cargo fmt --all` opened this script until 2026-10-17; a formatter now waits for the user's
    # `authorize commit`, which is not what this case is about.
    DecisionCase(
        "allow-multi-line-build-script",
        "cargo test -p er-soulsformats\ncargo check -p er-quickload --all-targets\necho built",
        "allow",
        "an ordinary multi-line script with nothing forbidden in it",
    ),
    DecisionCase(
        "deny-unscoped-cargo-on-a-separator-less-second-line",
        "cargo fmt --all\ncargo check --all-targets\necho built",
        "deny",
        "the same script before it was scoped: the newline is not a separator the engine "
        "preserves, so this is the production path require_scoped_cargo's opa suite cannot reach",
    ),
    DecisionCase(
        "allow-line-continuation-splitting-one-command",
        "cargo xwin build --release \\\n  --target x86_64-pc-windows-msvc \\\n  -p er-quickload",
        "allow",
        "a continuation joins lines; it is not a boundary",
    ),
    DecisionCase(
        "allow-shell-variable-bookkeeping",
        './scripts/check-no-timeouts.py\nrc=$?\necho "$rc"',
        "allow",
        "separating these lines must not make the bookkeeping look like a new command",
    ),
    DecisionCase(
        "allow-python-heredoc-body",
        "python3 - <<'PY'\nimport os\nFOO=os.getpid()\nPY",
        "allow",
        "heredoc bodies are interpreter input, not shell",
    ),
    DecisionCase(
        "allow-multi-line-script-with-command-substitution",
        'run_id=$(date +%s)\nlog_dir="target/runtime-probe/$run_id"\nmkdir -p "$log_dir"',
        "allow",
        "command substitution is a fail-safe passthrough, so this is untouched",
    ),
    DecisionCase(
        "allow-benign-single-line",
        "echo hello",
        "allow",
        "control: the shim must not deny everything",
    ),
    # --- Multi-line forms the rewrite does reach, kept honest ----------------
    DecisionCase(
        "deny-crlf-two-line-push-main",
        "echo hi\r\ngit push origin main",
        "deny",
        "a CR before the newline does not hide the boundary",
    ),
    DecisionCase(
        "deny-line-after-data-heredoc-terminator",
        "cat > docs/guards.md <<'EOF'\ndocumentation\nEOF\ngit push origin main",
        "deny",
        "the body is data, but the line after the terminator is command text again",
    ),
    # The holes measured 2026-10-16: a backtick in a heredoc body hid the line after the
    # terminator from every guard. `cat >` rather than `git commit -F -` so no commit-gating
    # policy can supply the deny these are about.
    DecisionCase(
        "deny-push-after-backtick-heredoc-body",
        "cat > docs/msg.txt <<'EOF'\nquote `echo $(date)` here\nEOF\ngit push origin main",
        "deny",
        "the push follows the terminator; a backtick in the body used to make the shim give up",
    ),
    DecisionCase(
        "deny-build-grep-after-backtick-heredoc-body",
        "cat > docs/msg.txt <<'EOF'\nquote `x` here\nEOF\ncargo build -p er-quickload 2>&1 | grep error",
        "deny",
        "the same hole, with the build piped into grep after the terminator",
    ),
    DecisionCase(
        "deny-push-after-backslash-tag-heredoc-body",
        "cat > docs/msg.txt <<\\EOF\nquote `x` here\nEOF\ngit push origin main",
        "deny",
        "`<<\\EOF` is a quoted tag too",
    ),
    DecisionCase(
        "deny-push-on-the-heredoc-opener-line",
        "cat > docs/msg.txt <<'EOF' ; git push origin main\nquote `x` here\nEOF",
        "deny",
        "a separator on the opener line keeps the statement after it a command",
    ),
    DecisionCase(
        "allow-message-quoting-a-substitution-build",
        "cat > docs/msg.txt <<'EOF'\nfix: quote `echo $(cargo build 2>&1) | grep error` in docs\nEOF",
        "allow",
        "a quoted-tag body is literal; this message was refused as a build piped into grep. Written "
        "to a file rather than to `git commit -F -`, because the commit gate refuses any heredoc "
        "commit on its own account",
    ),
    DecisionCase(
        "deny-two-line-push-inside-double-quoted-bash-c",
        'bash -c "echo hi\ngit push origin main"',
        "deny",
        "the payload keeps its newline, and commands.rego re-scans a payload on its own",
    ),
    DecisionCase(
        "deny-indented-second-line-push",
        "if true; then\n    git push origin main\nfi",
        "deny",
        "leading whitespace on the second line must not hide it",
    ),
    DecisionCase(
        "deny-herestring-then-push-main",
        'python3 -c "print(1)" <<< "x"\ngit push origin main',
        "deny",
        "`<<<` has no multi-line body, so the heredoc read yields and the quote scan carries on",
    ),
    DecisionCase(
        "deny-unbalanced-quote-then-push-main",
        "echo 'unbalanced\ngit push origin main",
        "deny",
        "the shim passes this through, and it already failed CLOSED: the engine keeps the "
        "newline (it reads the rest as quoted) and the policies fall back to the raw text",
    ),
    # Pinned as known-open `allow` until 2026-10-16. The shim still
    # passes two heredocs through untouched, but commands.rego's heredoc_resolved reads up to
    # four in the collapsed text and writes a separator after each terminator, so the push on
    # the last line is in command position again.
    DecisionCase(
        "deny-two-heredocs-then-push-main",
        "cat <<'A' > x\none\nA\ncat <<'B' > y\ntwo\nB\ngit push origin main",
        "deny",
        "two heredocs are read in order and the line after the second terminator is a command",
    ),
    # --- Known-open, pinned so the residue stays visible ----------------------
    #
    # Each of these is a shape the shim deliberately hands over unchanged because it cannot
    # tell quoted from unquoted in it, and guessing would break working commands (see the
    # residue notes in cupcake-hook.sh). They are exactly as open as they were before this
    # change -- nothing regressed -- and they are pinned as `allow` so that closing one shows
    # up here as a red test rather than going unnoticed.
    DecisionCase(
        "known-open-command-substitution-then-push-main",
        "run_id=$(date +%s)\ngit push origin main",
        "allow",
        "KNOWN-OPEN: `$(` makes the quote-span read meaningless, so the text is passed through",
    ),
    DecisionCase(
        "known-open-backtick-then-push-main",
        "echo `date`\ngit push origin main",
        "allow",
        "KNOWN-OPEN: same reason as `$(`",
    ),
]


def check_modes() -> list[str]:
    failures: list[str] = []
    for mode in MODES:
        code, stdout, stderr = run(mode, DENIED_COMMAND)
        if code != 0:
            failures.append(f"{mode}: denied-command run exited {code}: {stderr[:200]!r}")
            continue
        got = verdict(stdout)
        if got != "deny":
            failures.append(
                f"{mode}: {DENIED_COMMAND!r} came back {got!r}, not 'deny' -- the guard did not run"
            )
        if len(stderr) > MAX_STDERR_BYTES:
            failures.append(
                f"{mode}: {len(stderr)}B of stderr (max {MAX_STDERR_BYTES}); is --log-level set?"
            )

        code, stdout, stderr = run(mode, ALLOWED_COMMAND)
        if code != 0:
            failures.append(f"{mode}: benign run exited {code}: {stderr[:200]!r}")
            continue
        if verdict(stdout) == "deny":
            failures.append(f"{mode}: {ALLOWED_COMMAND!r} was denied; the shim denies everything")
    return failures


def check_rewrites() -> list[str]:
    failures: list[str] = []
    for case in REWRITE_CASES:
        try:
            got = normalized_command(case.command)
        except AssertionError as exc:  # the normaliser itself blew up
            failures.append(f"{case.name}: {exc}")
            continue
        if got != case.expected:
            failures.append(f"{case.name}: rewrote to {got!r}, expected {case.expected!r}")
    return failures


def check_decisions() -> list[str]:
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="hook-shim-commit-auth-") as directory:
        for case in DECISION_CASES:
            extra_event, extra_env = (commit_authorized(case.name, case.command, Path(directory))
                                      if case.authorize_commit else (None, {}))
            failure = check_decision(case, extra_event, {**case.env, **extra_env})
            if failure:
                failures.append(failure)
    return failures


def check_decision(case: DecisionCase, extra_event: dict | None, env: dict[str, str]) -> str | None:
    code, stdout, stderr = run("default", case.command, signal_env(env), extra_event)
    if code != 0 and not stdout.strip():
        return f"{case.name}: shim exited {code} with no decision: {stderr[:200]!r}"
    got = verdict(stdout)
    if got != case.expected:
        return f"{case.name}: got {got!r}, expected {case.expected!r} -- {case.why}"
    return None


# A command long enough that the engine's wasm module runs out of linear memory. Built rather
# than written out, because the length is the point and a literal this size would be unreadable.
#
# The failure it pins is the worst one this file exists for: an evaluation that runs out of
# memory prints `{}` at exit 0, which is indistinguishable from "every policy allowed you" --
# so the engine going down reads as permission. One investigation recorded four of these in
# one child session, each classified by the agent that hit it as a guard blocking artifact
# writes, when what had actually happened is that no guard answered at all.
#
# 300,000 bytes is about twice the 127,735 the ceiling survived on the policy set of 2026-09-22,
# so this stays a genuine abort if the engine gets more efficient, and the guard keeps its
# meaning if it does not. Re-measured 2026-10-16 by bisecting this exact line through the shim:
# the last passing length is 80,038 bytes both before and after the literal-heredoc reader in
# commands.rego, because this body's first backtick has fewer than two words in front of it and
# the reader refuses before it splits. A body the reader does take (a prose line with a
# backtick in it) passes up to 78,421 bytes, against 81,963 before.
ABORTING_COMMAND = "cat > handoffs/audit.md <<'EOF'\n" + (
    "- `crates/er-x/src/f.rs`: the 'host' & \"invader\" pair | one line of an audit\n" * 3600
) + "EOF"


def check_abort_is_not_an_allow() -> list[str]:
    """An evaluation the engine cannot finish must refuse, not fall silent."""
    code, stdout, raw_stderr = run("default", ABORTING_COMMAND)
    # `run` hands stderr back as bytes, because one of its other assertions is about how many
    # of them there are.
    stderr = raw_stderr.decode("utf-8", "replace")
    failures: list[str] = []
    if "aborted execution" not in stderr and "Policy evaluation failed" not in stderr:
        # Not a failure of the shim: the engine got better, or the policy set got cheaper, and
        # this case no longer reaches the abort it is here to describe. Say so rather than
        # asserting on a condition that is no longer reachable.
        print(
            "[test-cupcake-hook-shim] note: the engine evaluated a "
            f"{len(ABORTING_COMMAND)}-byte command without aborting; "
            "raise ABORTING_COMMAND or retire this case"
        )
        return failures
    if code != 0:
        failures.append(f"abort case: shim exited {code}, which loses the decision on stdout")
    if verdict(stdout) != "deny":
        failures.append(
            "abort case: the engine aborted and the shim did not deny -- "
            f"got {verdict(stdout)!r}, so a wasm out-of-memory reads as an allow"
        )
    return failures


# An engine that cannot start is the case Claude Code hides from the agent: cupcake exits 1 with
# nothing on stdout, and a hook's exit other than 0 or 2 reaches the user alone. A TMPDIR that
# does not exist stops the engine before any policy loads, the same way the full /tmp of
# 2026-10-16 did, and its stderr names that cause:
#
#     Fatal: Cupcake engine failed to initialize: Failed to create temp directory for OPA ...
#
# TMPDIR alone stopped doing that on 2026-11-18. The cupcake build installed that day (fork
# commit c407265, "keep temp files off /tmp") overwrites TMPDIR at startup with CUPCAKE_TMPDIR,
# or with $XDG_CACHE_HOME/cupcake/tmp, and leaves it alone only when that directory cannot be
# created. So every engine-failure case got a working engine and an ordinary verdict back. A
# CUPCAKE_TMPDIR under /dev/null can never be created (ENOTDIR), which hands the dead TMPDIR
# back to the engine. On a build without the relocation the extra variable is ignored.
FAILING_ENGINE = {
    "TMPDIR": "/nonexistent-cupcake-hook-test-dir",
    "CUPCAKE_TMPDIR": "/dev/null/cupcake-hook-test-dir",
}
FAILURE_CAUSE = "Failed to create temp directory"


def hook_event(name: str, **fields: object) -> dict:
    return {
        "session_id": "shim-test",
        "transcript_path": "/tmp/does-not-exist.jsonl",
        "cwd": str(REPO),
        "hook_event_name": name,
        "permission_mode": "default",
        **fields,
    }


@dataclass
class FailureCase:
    name: str
    payload: dict
    # The field of the reply Claude Code delivers to the agent for this event, and the
    # decision that must accompany it ("" for none).
    field: str
    decision: str


ENGINE_FAILURE_CASES = [
    FailureCase(
        "tool call",
        hook_event("PreToolUse", tool_name="Bash", tool_input={"command": ALLOWED_COMMAND}),
        "permissionDecisionReason",
        "deny",
    ),
    FailureCase("prompt", hook_event("UserPromptSubmit", prompt="hello"), "additionalContext", ""),
    FailureCase(
        "edit",
        hook_event(
            "PostToolUse",
            tool_name="Write",
            tool_input={"file_path": str(REPO / "x.txt"), "content": "x"},
            tool_response={"success": True},
        ),
        "additionalContext",
        "",
    ),
    FailureCase("session start", hook_event("SessionStart", source="startup"), "additionalContext", ""),
    FailureCase("stop", hook_event("Stop", stop_hook_active=False), "reason", "block"),
    # The re-entry after that block: let it through, or a lasting failure holds the turn open.
    FailureCase("stop re-entry", hook_event("Stop", stop_hook_active=True), "systemMessage", ""),
]


def check_engine_failure_reaches_agent(shim: Path = SHIM) -> list[str]:
    """A run with no verdict must come back in a field the agent reads, naming the cause."""
    failures: list[str] = []
    env = signal_env(FAILING_ENGINE)
    for case in ENGINE_FAILURE_CASES:
        code, stdout, _ = run_bounded(["bash", str(shim)], json.dumps(case.payload).encode(), env)
        label = f"engine failure, {case.name}"
        if code != 0:
            failures.append(f"{label}: exited {code}, which Claude Code shows the user alone")
            continue
        try:
            reply = json.loads(stdout)
        except ValueError:
            failures.append(f"{label}: stdout is not JSON: {stdout[:200]!r}")
            continue
        specific = reply.get("hookSpecificOutput") or {}
        text = specific.get(case.field) or reply.get(case.field) or ""
        if FAILURE_CAUSE not in text:
            failures.append(f"{label}: {case.field} does not name the cause: {text[:200]!r}")
        if specific and specific.get("hookEventName") != case.payload["hook_event_name"]:
            failures.append(
                f"{label}: hookEventName {specific.get('hookEventName')!r} does not match the "
                "event, so Claude Code drops the reply"
            )
        got = specific.get("permissionDecision") or reply.get("decision") or ""
        if got != case.decision:
            failures.append(f"{label}: decision {got!r}, expected {case.decision!r}")
    return failures


def print_table() -> int:
    """Before (raw event straight to cupcake) beside after (through the shim)."""
    width = max(len(case.name) for case in DECISION_CASES)
    print(f"{'case'.ljust(width)}  {'want':6}  {'BEFORE':7}  {'AFTER':7}  changed")
    for case in DECISION_CASES:
        env = signal_env(case.env)
        before = run_raw(case.command, env)
        after = verdict(run("default", case.command, env)[1])
        changed = "yes" if before != after else ""
        flag = "" if after == case.expected else "   <-- MISMATCH"
        print(
            f"{case.name.ljust(width)}  {case.expected:6}  {before:7}  {after:7}  {changed}{flag}"
        )
    return 0


def main() -> int:
    # Yield the CPU before the first hook runs (scripts/check-cupcake-courtesy.py). Its starved-
    # window timeout below is what makes `SCHED_IDLE` safe here.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import cpu_courtesy

    cpu_courtesy.apply("test-cupcake-hook-shim")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--table",
        action="store_true",
        help="print the before/after decision table instead of asserting",
    )
    parser.add_argument(
        "--engine-failure-only",
        metavar="WRAPPER",
        type=Path,
        help="run only the engine-failure cases, against WRAPPER (for the global hook's copy)",
    )
    args = parser.parse_args()

    if args.engine_failure_only:
        failures = check_engine_failure_reaches_agent(args.engine_failure_only)
        for failure in failures:
            print(f"[test-cupcake-hook-shim] FAIL: {failure}")
        if not failures:
            print(
                f"[test-cupcake-hook-shim] ok ({len(ENGINE_FAILURE_CASES)} engine-failure "
                f"replies from {args.engine_failure_only})"
            )
        return 1 if failures else 0
    if not SHIM.exists():
        print(f"[test-cupcake-hook-shim] FAIL: missing {SHIM}")
        return 1
    if args.table:
        return print_table()

    failures = (
        check_modes()
        + check_rewrites()
        + check_decisions()
        + check_abort_is_not_an_allow()
        + check_engine_failure_reaches_agent()
    )
    if failures:
        for failure in failures:
            print(f"[test-cupcake-hook-shim] FAIL: {failure}")
        return 1
    print(
        f"[test-cupcake-hook-shim] ok ({len(MODES)} permission modes: {', '.join(MODES)}; "
        f"{len(REWRITE_CASES)} newline-rewrite shapes; {len(DECISION_CASES)} live decisions)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
