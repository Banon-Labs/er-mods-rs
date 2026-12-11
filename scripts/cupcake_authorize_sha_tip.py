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

It also reads the branch tips of every other repository the session worked in, because a phrase
for a branch of another repository is a real tip there. The false positive this was added for: a
closer handed over `authorize 37d2294b9cef7ba566f32dd058bb7d9042e5fb0d`, the exact output of
`git -C ~/.config/cupcake rev-parse refs/heads/<branch>`, for a branch the
session had committed to with `git -C ~/.config/cupcake/.worktrees/... commit`, and the guard
halted because it looked only at this repository. The other repositories are found in two places:

- every Bash command of the session's main transcript: the `-C <dir>` and `--git-dir=<dir>` global
  options of each `git` call, and the `cd <dir>` of a command that also runs git;
- every absolute path (or `~/` path) the closing message names, cut back to its nearest existing
  directory.

Each directory is resolved to its repository with `git rev-parse --git-common-dir`, so a repository
reached through several worktrees is read once. At most `MAX_DIRS` directories are asked. A
directory that is not in a repository answers nothing and is skipped. An invented sha still matches
no tip in any repository, so the e4c790bf incident still halts. A branch of another repository is
named `<branch> (in <repository>)`, so the nearest-branch hint says where it lives.

Output, one line, or nothing:

    AUTHSHANOTIP:<sha>[ <sha>...]\t<nearest branch>\t<its tip>

The nearest branch is the one whose tip shares the longest leading run of hex digits with the
first unmatched sha, when that run is at least 7 long: the branch the phrase was most likely meant
for. Both fields are empty otherwise.

Test seams: `CUPCAKE_AUTHORIZE_BRANCH_TIPS_OVERRIDE` replaces the git reads of the cwd and this
checkout with text in the shape `git for-each-ref --format='%(objectname) %(refname:short)'` prints.
`CUPCAKE_AUTHORIZE_SESSION_REPO_TIPS_OVERRIDE` is a JSON object `{"<dir>": "<that text>"}` that
replaces the reads of the directories found in the session; a found directory it does not name
reads nothing. When either is set, git does not run at all. Only the regression tests set them;
the Stop hook's environment is Claude Code's, which the agent cannot write.
"""
from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys

TAG = "AUTHSHANOTIP:"
OVERRIDE_ENV = "CUPCAKE_AUTHORIZE_BRANCH_TIPS_OVERRIDE"
SESSION_OVERRIDE_ENV = "CUPCAKE_AUTHORIZE_SESSION_REPO_TIPS_OVERRIDE"
#: The shortest sha the push guard accepts, and the shortest shared run that names a nearest branch.
MIN_SHA = 7
#: At most this many shas are judged per message.
MAX_SHAS = 8
GIT_SECONDS = 2.0
#: At most this many directories are resolved to repositories per message, the cwd and this
#: checkout included; the session's most recent ones are kept.
MAX_DIRS = 24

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


# Shell words that separate one command from the next, as shlex's punctuation_chars splits them.
_SEPARATORS = {";", "&", "&&", "|", "||", "(", ")", "|&", ";;"}
# `git` global options that take the next word as their value.
_GIT_VALUE_OPTS = {"-c", "--namespace", "--work-tree", "--exec-path", "--config-env"}
# A path the closing message names: absolute, or under `~/`, made of the characters a path in prose
# or a code span carries.
PATH_RE = re.compile(r"(?<![\w.~/-])(~?/[A-Za-z0-9._+@%=,:/-]+)")


def _expand(word: str, cwd: str) -> str:
    """`word` as a directory path: `~` and `$HOME` expanded, a relative path joined to `cwd`.
    Empty for a word that still holds shell syntax this cannot evaluate."""
    word = word.strip()
    for prefix in ("${HOME}", "$HOME"):
        if word == prefix or word.startswith(prefix + "/"):
            word = os.path.expanduser("~") + word[len(prefix):]
    word = os.path.expanduser(word)
    if not word or any(c in word for c in "$`*?[{"):
        return ""
    if not os.path.isabs(word):
        if not cwd:
            return ""
        word = os.path.join(cwd, word)
    return os.path.normpath(word)


def _words(command: str) -> list[str]:
    try:
        lex = shlex.shlex(command, posix=True, punctuation_chars=True)
        lex.whitespace_split = True
        return list(lex)
    except ValueError:
        return command.split()


def command_repo_dirs(command: str, cwd: str = "") -> list[str]:
    """The directories one shell command runs git in: each `git` call's `-C <dir>`, `-C<dir>` and
    `--git-dir[=]<dir>`, and, when the command runs git at all, its `cd <dir>`."""
    words = _words(command or "")
    found: list[str] = []
    cds: list[str] = []
    runs_git = False
    at_start = True
    i = 0
    while i < len(words):
        word = words[i]
        if word in _SEPARATORS:
            at_start = True
            i += 1
            continue
        if at_start and word == "cd" and i + 1 < len(words) and words[i + 1] not in _SEPARATORS:
            cds.append(words[i + 1])
        at_start = False
        i += 1
        if word != "git" and not word.endswith("/git"):
            continue
        runs_git = True
        while i < len(words):
            opt = words[i]
            if opt in ("-C", "--git-dir") and i + 1 < len(words):
                found.append(words[i + 1])
                i += 2
            elif opt.startswith("-C") and len(opt) > 2:
                found.append(opt[2:])
                i += 1
            elif opt.startswith("--git-dir="):
                found.append(opt.split("=", 1)[1])
                i += 1
            elif opt in _GIT_VALUE_OPTS:
                i += 2
            elif opt.startswith("-") and opt not in _SEPARATORS:
                i += 1
            else:
                break
    if runs_git:
        found.extend(cds)
    dirs: list[str] = []
    for word in found:
        path = _expand(word, cwd)
        if path and path not in dirs:
            dirs.append(path)
    return dirs


def text_repo_dirs(text: str) -> list[str]:
    """The nearest existing directory of every absolute or `~/` path `text` names, in order."""
    dirs: list[str] = []
    for m in PATH_RE.finditer(text or ""):
        path = _expand(m.group(1).rstrip(".,:;"), "")
        while path and path != "/" and not os.path.isdir(path):
            path = os.path.dirname(path)
        if path and path != "/" and path not in dirs:
            dirs.append(path)
    return dirs


def session_repo_dirs(turns, closing: str, cwd: str = "") -> list[str]:
    """The directories whose repositories the session worked in: those of every Bash command in
    `turns`, most recent first, then those `closing` names."""
    dirs: list[str] = []
    for turn in reversed(turns or []):
        for block in reversed(turn.tools("Bash")):
            command = (block.get("input") or {}).get("command")
            if isinstance(command, str):
                for path in command_repo_dirs(command, cwd):
                    if path not in dirs:
                        dirs.append(path)
    for path in text_repo_dirs(closing):
        if path not in dirs:
            dirs.append(path)
    return dirs


def _git(directory: str, args: list[str], env: dict) -> str | None:
    try:
        proc = subprocess.run(["git", "-C", directory, *args], capture_output=True, text=True,
                              timeout=GIT_SECONDS, env=env)
    except (OSError, subprocess.SubprocessError):
        return None
    return proc.stdout if proc.returncode == 0 else None


def _label(branch: str, repo: str) -> str:
    return f"{branch} (in {repo})"


def read_tips(dirs: list[str], others: list[str] | tuple = ()) -> dict[str, str] | None:
    """The local branch tips of the repositories `dirs` and `others` belong to, or None when git
    answered for none of them. A branch of a repository that only `others` reaches is named
    `<branch> (in <repository>)`."""
    override = os.environ.get(OVERRIDE_ENV)
    session_override = os.environ.get(SESSION_OVERRIDE_ENV)
    if override is not None or session_override is not None:
        tips = parse_refs(override or "")
        try:
            mapping = json.loads(session_override or "{}")
        except ValueError:
            mapping = {}
        for directory in others:
            refs = mapping.get(directory) if isinstance(mapping, dict) else None
            if isinstance(refs, str):
                for branch, tip in parse_refs(refs).items():
                    tips.setdefault(_label(branch, directory), tip)
        return tips
    env = {k: v for k, v in os.environ.items() if k not in GIT_PINS}
    tips: dict[str, str] = {}
    answered = False
    seen: set[str] = set()
    asked = [(d, False) for d in dirs] + [(d, True) for d in others]
    for directory, other in asked[:MAX_DIRS]:
        if not directory or not os.path.isdir(directory):
            continue
        common = _git(directory, ["rev-parse", "--path-format=absolute", "--git-common-dir"], env)
        common = os.path.normpath(common.strip()) if common and common.strip() else ""
        if not common or common in seen:
            continue
        seen.add(common)
        refs = _git(directory, ["for-each-ref", "--format=%(objectname) %(refname:short)",
                                "refs/heads"], env)
        if refs is None:
            continue
        answered = True
        repo = os.path.dirname(common) if os.path.basename(common) == ".git" else common
        for branch, tip in parse_refs(refs).items():
            tips.setdefault(_label(branch, repo) if other else branch, tip)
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
    cwd = _event_cwd()
    others = session_repo_dirs(hook.turns, closing, cwd)
    verdict = judge(closing, read_tips([cwd, repo_root], others))
    if verdict is not None:
        print(facts_line(verdict))


# --- selftest -----------------------------------------------------------------------------------


def selftest() -> int:
    import shutil
    import tempfile
    from pathlib import Path

    # The selftest's git and signal runs are judged by scripts/starved_or_hung.py rather than cut
    # at a wall-clock bound: starved under the check suite's SCHED_IDLE they get more windows.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import starved_or_hung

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

    # Which directories a Bash command runs git in.
    home = os.path.expanduser("~")
    cup = f"{home}/.config/cupcake/.worktrees/pr-body-count-names-match"
    case("the false positive's commit: `git -C <worktree of another repo> commit`",
         command_repo_dirs(f"git -C {cup} commit -m 'fix: count names'"), [cup])
    case("`-C` after `-c key=value`, with `~` expanded",
         command_repo_dirs("git -c core.hooksPath=/dev/null -C ~/r push origin b"), [f"{home}/r"])
    case("`$HOME` and `${HOME}` expand",
         command_repo_dirs("git -C $HOME/a log; git -C ${HOME}/b log"), [f"{home}/a", f"{home}/b"])
    case("`-C<dir>` glued, and `--git-dir=`",
         command_repo_dirs("git -C/x/y status && git --git-dir=/r/.git log"), ["/x/y", "/r/.git"])
    case("a quoted path keeps its spaces",
         command_repo_dirs("git -C '/a b/c' rev-parse HEAD"), ["/a b/c"])
    case("`cd <dir>` counts when the command runs git",
         command_repo_dirs("cd /a/b && git commit -F msg"), ["/a/b"])
    case("`cd <dir>` alone does not", command_repo_dirs("cd /a/b && ls"), [])
    case("a relative `-C` joins the cwd", command_repo_dirs("git -C sub log", "/c"), ["/c/sub"])
    case("a relative `-C` with no cwd is dropped", command_repo_dirs("git -C sub log"), [])
    case("an unexpanded variable is dropped", command_repo_dirs('git -C "$X" log'), [])
    case("a subcommand's own `-C` is not a global option",
         command_repo_dirs("git commit -C HEAD"), [])
    case("unbalanced quotes fall back to splitting on spaces",
         command_repo_dirs("git -C /q/r commit -m 'unclosed"), ["/q/r"])
    case("no git, no directory", command_repo_dirs("python3 -C /x"), [])

    # The git reader, against throwaway repositories with linked worktrees.
    if shutil.which("git") is None:
        failures.append("git is not installed, so the reader cases cannot run")
    else:
        saved = os.environ.pop(OVERRIDE_ENV, None)
        saved_session = os.environ.pop(SESSION_OVERRIDE_ENV, None)
        try:
            with tempfile.TemporaryDirectory(prefix="authorize-sha-tip-") as tmp:
                repo, linked = Path(tmp, "repo"), Path(tmp, "linked")
                env = {k: v for k, v in os.environ.items() if k not in GIT_PINS}

                def git(*args: str, cwd: Path = repo) -> str:
                    return starved_or_hung.run(["git", "-c", "core.hooksPath=/dev/null", *args], cwd=cwd,
                                               text=True, check=True, window=10, env=env).stdout.strip()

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

                # A second repository the session worked in through one of its worktrees.
                other, other_wt = Path(tmp, "other"), Path(tmp, "other-wt")
                other.mkdir()
                git("init", "-q", "-b", "main", ".", cwd=other)
                git("config", "user.email", "selftest@example.invalid", cwd=other)
                git("config", "user.name", "selftest", cwd=other)
                git("config", "commit.gpgsign", "false", cwd=other)
                git("commit", "-q", "--allow-empty", "-m", "base", cwd=other)
                git("worktree", "add", "-q", "-b", "fix/count", str(other_wt), cwd=other)
                git("commit", "-q", "--allow-empty", "-m", "fix", cwd=other_wt)
                fix_tip = git("rev-parse", "refs/heads/fix/count", cwd=other)
                other_main = git("rev-parse", "refs/heads/main", cwd=other)
                both = read_tips([str(repo)], [str(other_wt)])
                case("another repository's branches are read, named with the repository",
                     both, {"main": main_tip, "feat/side": side_tip,
                            f"fix/count (in {other})": fix_tip, f"main (in {other})": other_main})
                case("the false positive: a tip of another repository the session worked in passes",
                     judge(f"authorize {fix_tip}", both), None)
                alone = judge(f"authorize {fix_tip}", read_tips([str(repo)]))
                case("... and halts when that repository is not among the session's",
                     alone[0] if alone else None, [fix_tip])
                forged_other = fix_tip[:8] + ("0" if fix_tip[8] != "0" else "1") + fix_tip[9:]
                case("an invented sha still halts, and the hint names the other repository",
                     judge(f"authorize {forged_other}", both),
                     ([forged_other], f"fix/count (in {other})", fix_tip))
                case("a repository reached as both home and other is read once, unlabelled",
                     read_tips([str(repo)], [str(linked), str(repo)]), got)
                case("home outside any repository: the other repository alone answers",
                     read_tips([tmp], [str(other)]),
                     {f"fix/count (in {other})": fix_tip, f"main (in {other})": other_main})
                case("the cap: directories past MAX_DIRS are not asked",
                     read_tips([tmp] * MAX_DIRS, [str(other)]), None)
                case("the closing message's paths are cut back to an existing directory",
                     text_repo_dirs(f"Committed in `{other_wt}/scripts/x.py` and {other}."),
                     [str(other_wt), str(other)])
                case("a path to nothing that exists past `/` names nothing",
                     text_repo_dirs("see /nonexistent-root-dir/a/b"), [])

                os.environ[OVERRIDE_ENV] = f"{real} chore/cleanup-wave2\n"
                case("the override replaces git", read_tips([str(repo)]), {"chore/cleanup-wave2": real})
                os.environ[SESSION_OVERRIDE_ENV] = json.dumps({"/fx/cup": f"{fix_tip} fix/count\n"})
                case("the session override replaces the other repositories' reads",
                     read_tips([str(repo)], ["/fx/cup", str(other)]),
                     {"chore/cleanup-wave2": real, "fix/count (in /fx/cup)": fix_tip})
                os.environ.pop(OVERRIDE_ENV)
                case("the session override alone also keeps git from running",
                     read_tips([str(repo)], ["/fx/cup"]), {"fix/count (in /fx/cup)": fix_tip})
        finally:
            os.environ.pop(OVERRIDE_ENV, None)
            os.environ.pop(SESSION_OVERRIDE_ENV, None)
            if saved is not None:
                os.environ[OVERRIDE_ENV] = saved
            if saved_session is not None:
                os.environ[SESSION_OVERRIDE_ENV] = saved_session

    # The signal through the shared runner, on a transcript and a hook event.
    root = Path(__file__).resolve().parents[1]
    signal = root / ".cupcake" / "signals" / "last_assistant_authorize_sha_tip.sh"
    if not signal.is_file():
        failures.append(f"missing signal script {signal}")
    else:
        with tempfile.TemporaryDirectory(prefix="authorize-sha-tip-signal-") as tmp:
            def run(text: str, override: str | None, session: dict | None = None,
                    command: str | None = None) -> str:
                transcript = Path(tmp, "t.jsonl")
                lines = [{"type": "user", "message": {"content": "push it"}}]
                if command is not None:
                    lines.append({"type": "assistant", "message": {"content": [
                        {"type": "tool_use", "name": "Bash", "id": "toolu_c1",
                         "input": {"command": command}}]}})
                    lines.append({"type": "user", "message": {"content": [
                        {"type": "tool_result", "tool_use_id": "toolu_c1", "content": "ok"}]}})
                lines.append({"type": "assistant",
                              "message": {"content": [{"type": "text", "text": text}]}})
                transcript.write_text("".join(json.dumps(x) + "\n" for x in lines),
                                      encoding="utf-8")
                env = {k: v for k, v in os.environ.items()
                       if k not in (OVERRIDE_ENV, SESSION_OVERRIDE_ENV)}
                if override is not None:
                    env[OVERRIDE_ENV] = override
                if session is not None:
                    env[SESSION_OVERRIDE_ENV] = json.dumps(session)
                event = {"hook_event_name": "Stop", "transcript_path": str(transcript), "cwd": tmp}
                proc = starved_or_hung.run(["bash", str(signal)], input=json.dumps(event), text=True,
                                           window=20, env=env)
                return proc.stdout.strip()

            refs = f"{real} chore/cleanup-wave2\n"
            case("signal: the invented sha halts",
                 run(f"Unpushed on chore/cleanup-wave2.\n\nauthorize {fake}", refs),
                 f"{TAG}{fake}\tchore/cleanup-wave2\t{real}")
            case("signal: the real tip passes", run(f"authorize {real}", refs), "")
            case("signal: a prefix of the real tip passes", run("authorize `e4c790bfda34`", refs), "")
            case("signal: `authorize commit` is untouched", run("authorize commit", refs), "")
            cupsha = "37d2294b9cef7ba566f32dd058bb7d9042e5fb0d"
            cupdir = "/fx/cupcake/.worktrees/pr-body-count-names-match"
            commit = f"git -C {cupdir} commit -F /tmp/msg"
            case("signal: a tip of a repository a session Bash command ran `git -C` in passes",
                 run(f"authorize {cupsha}", refs, {cupdir: f"{cupsha} fix/x\n"}, commit), "")
            case("signal: the same sha with no such command in the session halts",
                 run(f"authorize {cupsha}", refs, {cupdir: f"{cupsha} fix/x\n"}),
                 f"{TAG}{cupsha}")  # the empty branch and tip fields; run() strips the line
            case("signal: an invented sha halts with that command in the session, naming the branch",
                 run(f"authorize {cupsha[:8]}{'0' * 32}", refs, {cupdir: f"{cupsha} fix/x\n"},
                     commit),
                 f"{TAG}{cupsha[:8]}{'0' * 32}\tfix/x (in {cupdir})\t{cupsha}")

    for failure in failures:
        print(f"FAIL {failure}")
    print("cupcake_authorize_sha_tip selftest: " + ("ok" if not failures else f"{len(failures)} failure(s)"))
    return 1 if failures else 0


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    sys.exit(0)
