#!/usr/bin/env python3
"""What does CI's `pr-title` checker say about each title a `gh pr create`/`edit` command sets?

Read by `.cupcake/signals/pr_title_check.sh` for the PreToolUse guard
`.cupcake/policies/claude/gh_pr_title_conventional.rego` (`ER-EFFECTS-PR-TITLE-CONVENTIONAL`).

Measured event: CI's `pr-title` job ("is the PR title a Conventional Commits subject") refused a
pull request title with

    `[conventional-commit-subject] REFUSED -- this subject`
    `problem : subject is 128 characters; the limit is 100`

while the guard said nothing: it carried its own copy of the type regex and checked no length.
The job runs `python3 scripts/conventional-commit-subject.py --subject "$PR_TITLE"`
(`.github/workflows/conventional-commits.yml`). This reader runs that same script's `main` with
the same arguments, so the local verdict and CI's cannot disagree, and the deny quotes the
checker's own words.

Which title belongs to the `gh pr` invocation is the policy's call (its tokenizer, heredoc cut and
nesting are tested in `.cupcake/tests/gh_pr_title_conventional_test.rego`). This reader collects
every value any `--title`/`-t` flag in the command could carry, over-collecting on purpose: plain
words, quoted words, `--title=`/`-t=`, and the same inside quoted arguments up to three levels
deep (`bash -c '...'`, the kitty helper's `-- '...'`). The policy looks up only the titles it
extracted. A title the reader missed has no verdict, and the policy allows it.

Prints, per candidate title (tabs, newlines and carriage returns in the title written `\\t`,
`\\n`, `\\r`):

    PRTITLE<tab>ok<tab><title>
    PRTITLE<tab>refused<tab><title>
    <the checker's stderr, as CI prints it>

and nothing when the command sets no title or the checker cannot be loaded.

    --signal     read the hook event on stdin
    --selftest   check the collection and the verdicts against the real checker
"""
from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import re
import shlex
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
CHECKER = REPO_ROOT / "scripts" / "conventional-commit-subject.py"

# Three levels of quoted nesting, as the policy reads.
MAX_DEPTH = 3
# A command longer than this is not scanned past it; the policy allows what has no verdict.
MAX_TEXT = 256 * 1024
MAX_CANDIDATES = 64

# One shell word, as the policy's token_pattern glues it: quoted, escaped and bare runs.
WORD = r"""(?:"(?:[^"\\]|\\[\s\S])*"|'[^']*'|\\[\s\S]|[^\s;|&()<>"'\\`])+"""
# A title flag at a word start, then `=` or blanks (a backslash-newline counts as a blank), then
# its value word.
TITLE_RE = re.compile(
    r"""(?:^|(?<=[\s;|&(`'"]))(?:--title|-t)(?:=|(?:[ \t]|\\\n)+)(?P<value>""" + WORD + ")"
)
PIECE_RE = re.compile(r""""(?:[^"\\]|\\[\s\S])*"|'[^']*'|\\[\s\S]|[^"'\\]+""")


def unquote(word: str) -> str:
    """What the shell hands the program for one word (the policy's word_value)."""
    out = []
    for piece in PIECE_RE.findall(word):
        if piece.startswith('"'):
            out.append(re.sub(r'\\([\\"$`])', r"\1", piece[1:-1]))
        elif piece.startswith("'"):
            out.append(piece[1:-1])
        elif piece.startswith("\\"):
            out.append(piece[1:])
        else:
            out.append(piece)
    return "".join(out)


def shell_words(text: str) -> list[str]:
    try:
        return shlex.split(text, posix=True)
    except ValueError:
        return []


def candidates(text: str, depth: int = 0, found: dict[str, None] | None = None) -> list[str]:
    """Every value a title flag in `text` could set, in first-seen order."""
    found = {} if found is None else found
    text = text[:MAX_TEXT]
    for match in TITLE_RE.finditer(text):
        found.setdefault(unquote(match.group("value")), None)
    words = shell_words(text)
    for i, word in enumerate(words):
        if word in ("--title", "-t") and i + 1 < len(words):
            found.setdefault(words[i + 1], None)
        elif word.startswith("--title="):
            found.setdefault(word[len("--title="):], None)
        elif word.startswith("-t="):
            found.setdefault(word[len("-t="):], None)
        if depth < MAX_DEPTH and "gh" in word and "pr" in word and any(c.isspace() for c in word):
            candidates(word, depth + 1, found)
    return list(found)[:MAX_CANDIDATES]


def load_checker():
    spec = importlib.util.spec_from_file_location("conventional_commit_subject", CHECKER)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {CHECKER}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def verdict(checker, title: str) -> tuple[bool, str]:
    """(accepted, stderr) from the checker's `main(["--subject", title])`, as CI runs it."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = checker.main(["--subject", title])
    return code == 0, err.getvalue()


def escape(title: str) -> str:
    return title.replace("\t", "\\t").replace("\n", "\\n").replace("\r", "\\r")


def judge_command(command: str, checker=None) -> str:
    if not re.search(r"gh\s+pr\s+(create|edit)", command):
        return ""
    titles = candidates(command)
    if not titles:
        return ""
    if checker is None:
        try:
            checker = load_checker()
        except Exception:  # noqa: BLE001 -- a checker that cannot load judges nothing; allow
            return ""
    lines = []
    for title in titles:
        try:
            ok, err = verdict(checker, title)
        except Exception:  # noqa: BLE001 -- no verdict for this title; the policy allows it
            continue
        if ok:
            lines.append(f"PRTITLE\tok\t{escape(title)}\n")
        else:
            lines.append(f"PRTITLE\trefused\t{escape(title)}\n{err.rstrip()}\n")
    return "".join(lines)


def judge(event: dict) -> str:
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return ""
    command = tool_input.get("command")
    if not isinstance(command, str):
        return ""
    return judge_command(command)


def blocks(output: str) -> dict[str, tuple[str, str]]:
    """title -> (verdict, message), parsed the way the policy parses it."""
    parsed = {}
    for block in output.split("PRTITLE\t")[1:]:
        header, _, message = block.partition("\n")
        kind, _, title = header.partition("\t")
        parsed[title] = (kind, message)
    return parsed


CI_TITLE = (
    "fix(check): the frida evidence wiring test waits on events, not a yield count, and the suite's "
    "children are judged, not cut"
)
CEL = "fix(er-cel-shade): start with cel shading off"


def selftest() -> int:
    failures: list[str] = []
    checker = load_checker()

    def expect_candidates(command: str, want: set[str], label: str) -> None:
        got = set(candidates(command))
        missing = want - got
        if missing:
            failures.append(f"{label}: candidates {sorted(got)!r} lack {sorted(missing)!r}")

    expect_candidates(f'gh pr create --title "{CEL}" --body-file /tmp/b.md', {CEL}, "double quotes")
    expect_candidates(f"gh pr create --title '{CEL}'", {CEL}, "single quotes")
    expect_candidates(f"gh pr create --title='{CEL}'", {CEL}, "--title= single")
    expect_candidates(f'gh pr create --title="{CEL}"', {CEL}, "--title= double")
    expect_candidates(f"gh pr create -t '{CEL}'", {CEL}, "-t")
    expect_candidates("gh pr create -t=untyped", {"untyped"}, "-t=")
    expect_candidates("gh pr create --title untyped", {"untyped"}, "bare")
    expect_candidates("gh pr create --draft \\\n  --title 'no type here'", {"no type here"}, "continuation")
    expect_candidates(f'bash -c "gh pr create --title \\"{CEL}\\""', {CEL}, "escaped in double-quoted wrapper")
    expect_candidates(f"bash -c \"gh pr create --title '{CEL}'\"", {CEL}, "single in double-quoted wrapper")
    expect_candidates("bash -c \"ssh host 'gh pr create --title untyped'\"", {"untyped"}, "two levels")
    expect_candidates(
        "python3 scripts/kitty-user-command.py --title 'push it' -- 'git push -u origin fix/x && "
        f"gh pr create --draft --title \"{CEL}\" --body-file /tmp/pr.md'",
        {CEL}, "kitty hand-off",
    )
    # An apostrophe in a heredoc body unbalances shlex; the flag scan still reads the title whole.
    heredoc = f"cat > /tmp/x.md <<'EOF'\nThe shader didn't start off.\nEOF\ngh pr create --title '{CEL}'"
    expect_candidates(heredoc, {CEL}, "after a heredoc with an apostrophe")
    delivered = (
        "cat > /tmp/x.md <<'EOF' ## Summary The shader didn't start off (it was `on`), so this "
        f"flips the default.\nEOF\ngh pr create --draft --title '{CEL}' --body-file /tmp/x.md"
    )
    expect_candidates(delivered, {CEL}, "heredoc as delivered")
    expect_candidates(f'gh pr create --title "{CI_TITLE}"', {CI_TITLE}, "the CI title")

    if judge_command("git commit -m 'no type here'", checker):
        failures.append("a command with no gh pr create/edit was judged")
    if judge_command("gh pr create --draft --fill", checker):
        failures.append("a gh pr create with no title produced output")

    # The verdicts come from the checker, and the message is what CI prints for that title.
    parsed = blocks(judge_command(f'gh pr edit 1 --title "{CI_TITLE}"', checker))
    kind, message = parsed.get(CI_TITLE, ("", ""))
    if kind != "refused" or f"subject is {len(CI_TITLE)} characters; the limit is 100" not in message:
        failures.append(f"the over-long title: {kind!r} {message!r}")
    ci = subprocess.run(
        [sys.executable, str(CHECKER), "--subject", CI_TITLE],
        capture_output=True, text=True, timeout=20, check=False,
    )
    if ci.returncode == 0 or ci.stderr.rstrip() != message.rstrip():
        failures.append("the message differs from the checker run as CI runs it")
    for title, want in [
        (CEL, "ok"),
        ("Merge branch 'main' into feature", "ok"),
        ("feat!: a breaking thing", "ok"),
        ("no type here", "refused"),
        ("feat:", "refused"),
        ("feature(x): close but not a listed type", "refused"),
    ]:
        got = blocks(judge_command(f"gh pr create --title {shlex.quote(title)}", checker)).get(title, ("",))[0]
        if got != want:
            failures.append(f"{title!r}: {got!r}, expected {want!r}")

    # A title with a tab or newline is escaped in the header, as the policy escapes it.
    if "PRTITLE\trefused\tno\\ttab\n" not in judge_command("gh pr create -t 'no\ttab'", checker):
        failures.append("a tab in a title is not escaped")

    # A checker that cannot load prints nothing.
    class Broken:
        def main(self, _argv):
            raise RuntimeError("boom")

    if judge_command("gh pr create --title untyped", Broken()):
        failures.append("a failing checker produced a verdict")

    # The signal path end to end.
    event = {"tool_input": {"command": "gh pr create --title untyped"}}
    proc = subprocess.run(
        [sys.executable, __file__, "--signal"], input=json.dumps(event),
        capture_output=True, text=True, timeout=20, check=False,
    )
    if not proc.stdout.startswith("PRTITLE\trefused\tuntyped\n[conventional-commit-subject] REFUSED"):
        failures.append(f"--signal printed {proc.stdout!r}")

    if failures:
        print("[cupcake_pr_title_check] SELFTEST FAILED", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("[cupcake_pr_title_check] selftest OK")
    return 0


def main(argv: list[str]) -> int:
    if argv[1:] == ["--selftest"]:
        return selftest()
    if argv[1:] == ["--signal"]:
        try:
            event = json.loads(sys.stdin.read() or "{}")
        except json.JSONDecodeError:
            return 0
        if isinstance(event, dict):
            sys.stdout.write(judge(event))
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
