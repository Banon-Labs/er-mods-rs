#!/usr/bin/env python3
"""Open a kitty split with a command pre-pasted for the user to run, and a comment saying why.

User directive 2026-10-13: a command the agent wants the user to run is never handed over as an
inline bash block. It goes into its own kitty window, focused, typed in but not submitted, under a
`#` comment block that says why it should be run. One window per command block.

    python3 scripts/kitty-user-command.py --title "push loading PR" \
        --why "The agent may not push; this publishes <branch>." \
        --why "Review the branch first: git log origin/main..<branch>" \
        -- 'git -C /abs/worktree push -u origin <branch>'

The window is a split: a new kitty window in the tab the agent session runs in (user request
2026-11-07: "Can we do kitty split instead of tab by default?"). `--tab` opens a new tab instead,
as every handed-over command did before. `placement` below says how the split finds that tab.

What lands in the window, in order:

  * each `--why` line, prefixed `# ` -- the interactive shells run fish, where a line starting with
    `#` is a comment, so it runs nothing and leaves the reason on screen;
  * the command, wrapped as `bash -c '<command>'`.

Both go in as one paste and nothing is submitted: the whole block waits at the prompt until the
user presses enter.

The wrap is there because the shells run fish and the commands are written in bash: `$(...)`,
`&&` chains and `VAR=value cmd` all mean something different, or nothing, to fish. The quoting is
`shlex.quote`, whose `'"'"'` spelling for an embedded single quote parses identically in bash and
fish, so a title like "account's" survives both shells. `--raw` skips the wrap for a command that
is already fish.

The listener is `$KITTY_LISTEN_ON`, never a fixed port: `kitty.conf` says
`listen_on tcp:127.0.0.1:0`, so the port is chosen when kitty starts and changes every restart.
A hard-coded 45678 in the global instructions was refused with "connection refused" on 2026-10-13.

`--dry-run` prints exactly what would be sent. `--selftest` proves the wrap round-trips the
awkward characters through both bash and fish without opening anything. `--live-selftest` (with
`--tab` for a tab) opens a real window the same way and also checks which tab it landed in.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import select
import shlex
import shutil
import subprocess
import sys
import time

# Upper bounds on polls of kitty's own state, not waits: each loop returns the moment kitty reports
# the condition. A new window's fish runs its config (fastfetch, direnv) before the first prompt, and
# text sent during that time is consumed by startup and never reaches the line editor (measured
# 2026-10-13). A paste took 3.4 s to reach the screen at a load average of 24 on 4 CPUs
# (2026-11-26).
SHELL_READY_DEADLINE_S = 20.0
SCREEN_DEADLINE_S = 20.0

#: What a helper opens: a split (a new window in the agent's own tab) by default, or a tab.
SPLIT = "split"
TAB = "tab"


def agent_window_id() -> str | None:
    """The kitty window this agent session runs in: `$KITTY_WINDOW_ID`, which kitty exports to the
    shells it starts. None when it is unset or not a number."""
    value = os.environ.get("KITTY_WINDOW_ID", "").strip()
    return value if value.isdigit() else None


def placement(kind: str, title: str) -> tuple[list[str], str]:
    """The `kitty @ launch` options that open the new window as `kind`, and where it lands, in words.

    A split is `--type=window`, a new window in an existing tab. Which tab is `--match`, a tab
    match for a launch: `window_id:<n>` is the tab holding window n, where `id:<n>` would look for a
    tab numbered n first. `--next-to` puts the new window beside the agent's own, and kitty ignores
    it unless that window is in the target tab (`kitty @ launch --help`, kitty 0.49.2), so both are
    given. `--location=split` splits the agent's window along its longer side in the `splits`
    layout; every other layout, including `fat`, the one the user's tabs start in, places the new
    window after it (kitty/layout/base.py). Without `$KITTY_WINDOW_ID` the split goes to the
    focused tab, and the words returned say so.
    """
    if kind == TAB:
        return ["--type=tab", f"--tab-title={title}"], "a new tab"
    argv = ["--type=window", "--location=split", f"--window-title={title}"]
    agent = agent_window_id()
    if agent is None:
        return argv, "the focused tab: KITTY_WINDOW_ID is not set, so the agent's own tab is unknown"
    return [*argv, f"--match=window_id:{agent}", f"--next-to=id:{agent}"], (
        f"the agent's tab, next to window {agent}"
    )


def tab_ids(listener: str, window_ids: list[int]) -> dict[int, int]:
    """Window id to tab id, for these windows only. `kitty @ ls` is matched to them, and only ids
    are read from it, so no other window's title or command line is listed."""
    query = " or ".join(f"id:{w}" for w in window_ids)
    listing = json.loads(kitty(listener, "ls", f"--match={query}"))
    wanted = set(window_ids)
    return {
        w["id"]: tab["id"]
        for os_window in listing
        for tab in os_window["tabs"]
        for w in tab["windows"]
        if w["id"] in wanted
    }

# Characters a handed-over command actually carried on 2026-10-13: an apostrophe in a PR title,
# a `$(...)` substitution, double quotes, `&&`, a backslash and a dollar sign.
SELFTEST_COMMANDS = (
    "echo \"fix(er-quickload): a second Steam account's folder\"",
    "echo $(printf '%s' nested) && echo 'single \"double\" inside'",
    "printf '%s\\n' 'back\\slash' '$HOME stays literal'",
)


# A command file of several lines, shaped like the one that was joined into one command: an
# assignment the later lines read, a line with single quotes, and a trailing comment line that
# must not swallow the status wrapper's closing parenthesis.
SELFTEST_COMMAND_FILE = (
    "E=/tmp/no-such-dir/er-frida-evidence.py\n"
    "printf '[%s]\\n' \"$E\" --waive --crate er-a --reason 'a waiver'\"'\"'s reason'\n"
    "x=$(printf '%s' two)\n"
    "printf '[%s]\\n' \"$x\" 'back\\slash' \"$HOME is expanded\"\n"
    "# a comment line last\n"
)


def read_command_file(path: str) -> str:
    """The command in `path`, its lines kept as lines.

    A multi-line file runs as bash runs the file: each line its own command, in order, an
    assignment visible to the lines after it. The lines used to be joined with spaces, so a file
    of `E=/path` then seven `python3 $E ...` lines became one command whose `E=` was a prefix and
    whose later `python3` words were arguments of the first. The newlines stay inside the
    `bash -c '...'` quotes, where fish keeps a pasted newline in the buffer, unrun."""
    with open(path, encoding="utf-8") as handle:
        return handle.read().strip()


def wrap(command: str, raw: bool) -> str:
    """The text left at the prompt."""
    return command if raw else f"bash -c {shlex.quote(command)}"


def with_status(command: str, status_file: str) -> str:
    """`command` reporting to `status_file`: a `started` line when the user presses enter, the
    command's own output, then `exit=<code>`, whether it succeeds or fails, so a watcher on the file
    sees the start and every end. Watching only what a command writes on success missed both
    (2026-11-17). A multi-line command goes in the subshell on lines of its own, so a comment on
    its last line cannot comment out the closing parenthesis; its exit code is its last
    command's, as when bash runs the file."""
    p = shlex.quote(status_file)
    body = f"(\n{command}\n)" if "\n" in command else f"( {command} )"
    return (f'echo "started $(date +%T)" >> {p}; {body} 2>&1 | tee -a {p}; '
            f'echo "exit=${{PIPESTATUS[0]}} $(date +%T)" >> {p}')


#: This checkout's scripts directory, for the absolute paths in the receiver commands it prints.
SCRIPTS_DIR = os.path.dirname(os.path.abspath(__file__))
#: Lines of a status file the follower passes on: the start and the end of the command.
STATUS_EVENT_RE = re.compile(r"^(?:started |exit=)")


def follow(status_file: str, out=sys.stdout, deadline_s: float | None = None) -> int:
    """Print each `started` and `exit=` line of `status_file` from its first byte, as they are
    written, and return after the first `exit=` line. Waits for the file to exist.

    The Monitor a status file needs, without `tail` or `grep` (2026-12-02, Monitor bn1jd6ugq: its
    `tail -n 0 -F | grep | monitor-throttle.py` delivered nothing for 30 minutes while `exit=0` was
    written 14 minutes in, because the tool shell's `grep` is the embedded ugrep, which held the
    match of `^started|^exit=|fail|X |merged|Merged` until its input ended, and `tail -F` never
    ends). From the first byte, so a Monitor armed after the user pressed enter, or re-armed after
    the command ended, still sees both lines; and it ends at `exit=`, so the Monitor ends with it."""
    # `tail -F` waits for the file to appear and for each write, so the follower blocks on its pipe
    # rather than polling; `select` bounds that wait only when a deadline is given.
    tail = subprocess.Popen(["tail", "-n", "+1", "-F", status_file], stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL)
    start = time.monotonic()
    buf = b""
    try:
        while True:
            if deadline_s is not None:
                left = deadline_s - (time.monotonic() - start)
                if left <= 0 or not select.select([tail.stdout], [], [], left)[0]:
                    return 1
            chunk = os.read(tail.stdout.fileno(), 65536)
            if not chunk:
                return 1
            buf += chunk
            *lines, buf = buf.split(b"\n")
            for raw in lines:
                line = raw.decode("utf-8", "replace")
                if STATUS_EVENT_RE.match(line):
                    out.write(line + "\n")
                    out.flush()
                    if line.startswith("exit="):
                        return 0
    finally:
        tail.kill()
        tail.wait()


def monitor_command(status_file: str) -> str:
    """The Monitor command for `status_file`: the follower above, through the throttle the Monitor
    guard (`monitor_rate_limit.rego`) requires as the last stage. No grep stage at all."""
    return (f"python3 {shlex.quote(os.path.join(SCRIPTS_DIR, 'kitty-user-command.py'))} --follow "
            f"{shlex.quote(os.path.abspath(status_file))} | python3 "
            f"{shlex.quote(os.path.join(SCRIPTS_DIR, 'monitor-throttle.py'))} 10")


# A `gh pr` subcommand that changes a pull request, with its target: a number or a pull URL.
GH_PR_CHANGE_RE = re.compile(
    r"\bgh\s+pr\s+(?P<verb>ready|merge|close|reopen)\s+"
    r"(?:(?:-R|--repo)[\s=]+(?P<pre>[^\s'\";&|]+)\s+)?"
    r"(?:https://github\.com/(?P<uowner>[^/\s]+)/(?P<urepo>[^/\s]+)/pull/(?P<unum>\d+)|(?P<num>\d+))"
    r"(?P<rest>[^\n;&|]*)",
)
REPO_FLAG_RE = re.compile(r"(?:-R|--repo)[\s=]+([^\s'\";&|]+)")


def github_polls(command: str) -> list[dict]:
    """For each pull request `command` changes with `gh pr ready|merge|close|reopen`, the
    `run_in_background` until-loop that exits when GitHub shows the change, judged by the last such
    verb in the command (ready, then merge, waits for the merge).

    A status file says only that the handed-over command ended; the user can also make the change
    outside the split (they had merged outside the split's flow before 2026-12-02), and an ask for
    a change on GitHub needs a wait that polls that state for the PR it names (AGENTS.md;
    `no_ask_without_receiver.rego`)."""
    last: dict[tuple[str, str], str] = {}
    for m in GH_PR_CHANGE_RE.finditer(command):
        number = m.group("unum") or m.group("num")
        if m.group("unum"):
            repo = f"{m.group('uowner')}/{m.group('urepo')}"
        else:
            post = REPO_FLAG_RE.search(m.group("rest") or "")
            repo = m.group("pre") or (post.group(1) if post else "")
        last[(number, repo)] = m.group("verb")
    polls = []
    for (number, repo), verb in last.items():
        view = f"gh pr view {number}" + (f" --repo {shlex.quote(repo)}" if repo else "")
        if verb == "ready":
            wait = f'until d=$({view} --json isDraft -q .isDraft) && [ "$d" = false ]; do sleep 20; done'
        elif verb == "reopen":
            wait = f'until s=$({view} --json state -q .state) && [ "$s" = OPEN ]; do sleep 20; done'
        else:
            wait = f'until s=$({view} --json state -q .state) && [ "$s" != OPEN ]; do sleep 20; done'
        polls.append({"pr": number, "repo": repo, "verb": verb,
                      "command": f"{wait}; {view} --json state,isDraft,mergedAt"})
    return polls


def receivers(status_file: str | None, command: str) -> dict:
    """What to arm before the turn ends: the Monitor for the status file and the GitHub polls."""
    out: dict = {}
    if status_file:
        out["monitor"] = monitor_command(status_file)
    polls = github_polls(command)
    if polls:
        out["github_polls"] = polls
    return out


def comment_lines(why: list[str]) -> list[str]:
    """The comment lines, one per reason line, each submitted on its own."""
    lines: list[str] = []
    for entry in why:
        for line in entry.splitlines() or [""]:
            lines.append(f"# {line}".rstrip())
    return lines


def pasted_block(comments: list[str], prompt_text: str) -> str:
    """The comments and the command as one block, comments first, nothing submitted."""
    return "\n".join([*comments, prompt_text])


def paste_into(listener: str, match: str, text: str) -> None:
    """Paste `text` at the cursor as one bracketed paste, submitting nothing.

    fish keeps a pasted newline in the buffer instead of running it, so the comments, pasted with
    a trailing newline, and then the command make one buffer: when the user presses enter the `#`
    lines are comments and the last line runs. The command is pasted only once the comments are
    on screen (`paste_and_confirm`), so it cannot land before them. Measured 2026-10-15: each
    comment used to be pasted and submitted on its own, with the next paste sent before fish had
    redrawn its prompt, and a tab came up as `bash -c '...'# <second comment>` -- the second
    comment landed after the command's closing quote. Keystrokes are no better: on 2026-10-13 the
    typed form lost the `'"'"'` quoting.
    """
    kitty(listener, "send-text", f"--match={match}", "--bracketed-paste=enable", "--stdin", stdin=text)


def kitty(listener: str, *argv: str, stdin: str | None = None) -> str:
    result = subprocess.run(
        ["kitty", "@", "--to", listener, *argv],
        input=stdin,
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )
    if result.returncode != 0:
        raise SystemExit(
            f"kitty @ {argv[0]} failed ({result.returncode}): {result.stderr.strip() or result.stdout.strip()}"
        )
    return result.stdout


def listener_or_exit() -> str:
    listener = os.environ.get("KITTY_LISTEN_ON", "").strip()
    if not listener:
        raise SystemExit(
            "KITTY_LISTEN_ON is not set, so there is no kitty to talk to. kitty.conf uses a random "
            "port (listen_on tcp:127.0.0.1:0); run this from a shell kitty started."
        )
    return listener


def window_size(listener: str, match: str) -> tuple[int, int]:
    """(rows, columns) of the one window `match` names, from `kitty @ ls`."""
    listing = json.loads(kitty(listener, "ls", f"--match={match}"))
    window = next(w for os_window in listing for tab in os_window["tabs"] for w in tab["windows"])
    return window["lines"], window["columns"]


def at_prompt(listener: str, match: str) -> bool:
    """kitty's shell integration marks each prompt, and `kitty @ ls` reports it per window."""
    listing = json.loads(kitty(listener, "ls", f"--match={match}"))
    return any(w.get("at_prompt") for os_window in listing for tab in os_window["tabs"] for w in tab["windows"])


def screen_text(listener: str, match: str, extent: str = "screen") -> str:
    """What the window shows: the visible rows, or with `extent="all"` the scrollback as well."""
    return kitty(listener, "get-text", f"--match={match}", f"--extent={extent}")


def poll(what: str, deadline_s: float, probe, window_id: str | None = None) -> None:
    """Ask kitty until it reports the condition. Each probe is a blocking `kitty @` round trip,
    which paces the loop; there is no sleep between them. A failure names the window when given
    one; `paste_and_confirm` closes a window whose paste failed (`close_failed_window`)."""
    deadline = time.monotonic() + deadline_s
    while not probe():
        if time.monotonic() > deadline:
            where = (f"; window {window_id} is still open (kitty @ get-text --match id:{window_id})"
                     if window_id else "")
            raise SystemExit(f"gave up after {deadline_s:.0f}s waiting for {what}{where}")


def launch_ready_window(listener: str, title: str, cwd: str, keep_focus: bool, kind: str) -> tuple[str, str]:
    """Open a split or a tab, and return its match spec and where it landed once its shell has
    drawn a prompt."""
    where_argv, where = placement(kind, title)
    argv = ["launch", *where_argv, f"--cwd={cwd}"]
    if keep_focus:
        argv.append("--keep-focus")
    window_id = kitty(listener, *argv).strip()
    if not window_id.isdigit():
        raise SystemExit(f"kitty @ launch did not return a window id: {window_id!r}")
    match = f"id:{window_id}"
    poll(f"the first prompt in window {window_id}", SHELL_READY_DEADLINE_S,
         lambda: at_prompt(listener, match), window_id)
    return match, where


def without_whitespace(text: str) -> str:
    return "".join(text.split())


def block_shown(text: str, comments: list[str], prompt_text: str) -> bool:
    """Whether `text`, read back from a window, holds the whole block in order.

    Compared without whitespace: a command longer than the window reads back split across lines,
    so a 359-character command came back as `--body` and `-file` on two lines and failed a plain
    substring test. Compared as one string rather than line by line, because the line-by-line
    check passed on 2026-10-15 for a tab whose second comment sat after the command.
    """
    return without_whitespace(pasted_block(comments, prompt_text)) in without_whitespace(text)


def tail_fills_screen(visible: str, comments: list[str], prompt_text: str) -> bool:
    """Whether the visible rows hold nothing but the end of the block.

    That is what fish shows of a command line taller than the window: the rows that end at the
    cursor, with the prompt and the first lines drawn nowhere, the scrollback included (measured
    2026-11-26: a 6-row, 171-column split given a 2094-character block held its last 886
    characters and nothing before them). It proves the paste reached the line editor and ends
    where the block ends, not that its start is there: a block that lost its start and is still
    taller than the window looks the same. `paste_and_confirm` covers the start by seeing the
    comments on screen before it pastes the command.
    """
    seen = without_whitespace(visible)
    return bool(seen) and without_whitespace(pasted_block(comments, prompt_text)).endswith(seen)


def pasted_landed(listener: str, match: str, comments: list[str], prompt_text: str) -> str | None:
    """How the block shows in the window: "whole" when all of it is there in order, scrollback
    included; "tail" when it is taller than the window and the visible rows are its end; None
    while neither holds.

    The scrollback counts because a block taller than the window scrolls its first lines off the
    visible rows. On 2026-11-26 a 6-row, 57-column split held a 640-character push command with a
    status file in 12 rows, the visible rows showed only its last line, and three hand-overs in one
    session reported failure for windows the user then ran the command from.
    """
    if block_shown(screen_text(listener, match, "all"), comments, prompt_text):
        return "whole"
    return "tail" if tail_fills_screen(screen_text(listener, match), comments, prompt_text) else None


def paste_and_confirm(listener: str, match: str, comments: list[str], prompt_text: str) -> str:
    """Paste the comments, wait until they show, then paste the command and wait until the whole
    block shows; return how it shows ("whole" or "tail").

    Two pastes because a block taller than the window can only be seen by its end
    (`tail_fills_screen`): seeing the comments first is what shows its start reached the line
    editor."""
    window_id = match.removeprefix("id:")
    how: list[str | None] = [None]

    def landed(head: list[str], text: str) -> bool:
        how[0] = pasted_landed(listener, match, head, text)
        return how[0] is not None

    try:
        if comments:
            paste_into(listener, match, pasted_block(comments, ""))
            poll("the comments to appear on screen", SCREEN_DEADLINE_S, lambda: landed(comments, ""))
        paste_into(listener, match, prompt_text)
        poll("the comments and the command to appear on screen", SCREEN_DEADLINE_S,
             lambda: landed(comments, prompt_text))
    except SystemExit as gave_up:
        raise SystemExit(close_failed_window(listener, match, str(gave_up), len(prompt_text))) from None
    return how[0]


def close_failed_window(listener: str, match: str, reason: str, length: int) -> str:
    """Close a window whose paste never showed whole, and say that nothing was handed over.

    The window used to stay open. A 4.5 KB `--command-file` of seventeen `&&`-joined waiver
    commands lost its first ~200 characters in the paste, the helper exited "gave up", and the
    agent still told the user the command was typed in. The user found a split holding a command
    cut in the middle of a word, which no one could run. A window that does not hold the whole
    command is not a hand-over, so it goes, and the message says so and shows what it held."""
    try:
        shown = screen_text(listener, match, "all").strip().splitlines()[-6:]
    except SystemExit:
        shown = []
    try:
        kitty(listener, "close-window", f"--match={match}")
    except SystemExit:
        pass
    held = "\n".join("    " + line for line in shown) or "    (nothing could be read)"
    return (f"NOT HANDED OVER: {reason}. The window ({match}) was closed, because it did not hold the "
            f"whole {length}-character command. It held, at its end:\n{held}\n"
            "Do not tell the user a command is waiting. Shorten the command (a loop instead of a "
            "repeated chain) and hand it over again.")


def open_window(title: str, cwd: str, comments: list[str], prompt_text: str, kind: str,
                arm: dict | None = None) -> int:
    listener = listener_or_exit()
    match, where = launch_ready_window(listener, title, cwd, keep_focus=False, kind=kind)
    how = paste_and_confirm(listener, match, comments, prompt_text)
    kitty(listener, "focus-window", f"--match={match}")
    window_id = int(match.removeprefix("id:"))
    print(json.dumps({
        "window_id": window_id, "window_type": kind, "placement": where, "title": title, "cwd": cwd,
        "pre_pasted": prompt_text, "on_screen": how, **(arm or {}),
    }))
    print_receivers(arm or {})
    return 0


def print_receivers(arm: dict) -> None:
    """The receivers in `arm`, one per line, for the agent to arm as printed."""
    if "monitor" in arm:
        print(f"Monitor (arm it now; it reads the status file from its first byte and ends at exit=):\n"
              f"  {arm['monitor']}")
    shown = {"ready": "out of draft", "merge": "merged or closed", "close": "closed or merged",
             "reopen": "open"}
    for poll in arm.get("github_polls", []):
        print(f"run_in_background (exits when GitHub shows #{poll['pr']} {shown[poll['verb']]}, "
              f"whether or not the split did it):\n  {poll['command']}")


def consume(window_id: int) -> int:
    """Print everything handed-over window `window_id` shows, scrollback included, then close it;
    refuse while its command still runs (no prompt). Reading and closing are one step so a closed
    hand-over is one whose output the agent has read: on 2026-11-17 a py-spy tab stayed open with
    "Errors: 22708" on screen that the agent never saw, and the user read the open tab as proof."""
    listener = listener_or_exit()
    match = f"id:{window_id}"
    if not json.loads(kitty(listener, "ls", f"--match={match}")):
        raise SystemExit(f"window {window_id} is not open")
    if not at_prompt(listener, match):
        print(f"window {window_id} is still running its command; read it again when it ends")
        return 2
    print(kitty(listener, "get-text", f"--match={match}", "--extent=all").rstrip())
    kitty(listener, "close-window", f"--match={match}")
    print(f"--- closed window {window_id} after printing it")
    return 0


def placement_check(listener: str, new_id: int, kind: str) -> tuple[bool | None, str]:
    """Whether the new window is where `kind` puts it: a split in the agent window's tab, a tab
    anywhere else. None when there is no agent window to compare with."""
    agent = agent_window_id()
    if agent is None:
        return None, "placement not checked: KITTY_WINDOW_ID is not set"
    tabs = tab_ids(listener, [int(agent), new_id])
    same = tabs.get(int(agent)) is not None and tabs.get(int(agent)) == tabs.get(new_id)
    ok = same if kind == SPLIT else not same
    return ok, (
        f"new window {new_id} is in tab {tabs.get(new_id)}, agent window {agent} in tab "
        f"{tabs.get(int(agent))}"
    )


def live_selftest(kind: str) -> int:
    """Run the production paste path against a real fish window and read back what fish executed.

    The offline selftest proves the wrap parses; it cannot prove the text arrives in the line
    editor intact, and on 2026-10-13 it did not, twice: first through keystroke typing, then
    because text sent before fish's first prompt was eaten by its startup. So this goes through
    the same launch, readiness wait, paste and on-screen check `open_window` uses -- comments with
    an apostrophe, then a command whose arguments carry one -- and only then submits the command
    and compares the printed arguments. It also reads which tab the window opened in: a split must
    share the agent window's tab, a tab must not. The scratch window opens without taking focus and
    is closed afterwards, and the probe command only prints its own arguments.

    It runs twice: once with a command longer than the window is wide, and once with a block
    taller than the window, which fish shows only the end of (`tail_fills_screen`).
    """
    listener = listener_or_exit()
    ok = live_probe(listener, kind, tall=False)
    ok = live_probe(listener, kind, tall=True) and ok
    ok = live_probe(listener, kind, tall=False, multiline=True) and ok
    print("live selftest:", "PASS" if ok else "FAILED")
    return 0 if ok else 1


def live_probe(listener: str, kind: str, tall: bool, multiline: bool = False) -> bool:
    comments = comment_lines(["why it's run", "second line"])
    match, _ = launch_ready_window(listener, "quote-probe", "/tmp", keep_focus=True, kind=kind)
    try:
        # The padding makes the command longer than any window is wide, so fish breaks it across
        # lines the way it broke the 359-character PR command; `tall` makes the block twice the
        # window's area, as the 640-character push command was in a 6-row split on 2026-11-26.
        # Its length is printed rather than the padding itself, because a wrapped output line
        # cannot be told from two lines on read-back.
        rows, cols = window_size(listener, match)
        padding = "w" * (2 * rows * cols if tall else 400)
        if multiline:
            # A command file's lines, pasted with their newlines: assignments the later lines
            # read, one line starting with `$` (fish's paste strips a `$ ` prompt prefix from each
            # line), and single quotes. Joined by spaces, `E=printf` would only prefix a command
            # whose `$E` is expanded before the assignment, so empty.
            probe = (f"p=\"{padding}\"\nE=printf\n$E '[%s]\\n' \"account's\" \"tail.md\"\n"
                     f"\"$E\" '[%s]\\n' \"${{#p}}\" && echo '[done]'")
        else:
            probe = f"p=\"{padding}\"; printf '[%s]\\n' \"account's\" \"tail.md\" \"${{#p}}\" && echo '[done]'"
        expected = f"[account's]\n[tail.md]\n[{len(padding)}]\n[done]\n"
        placed, placed_words = placement_check(listener, int(match.removeprefix("id:")), kind)
        how = paste_and_confirm(listener, match, comments, wrap(probe, raw=False))
        # The block must still be waiting at the prompt: a pasted newline that ran the buffer
        # early would hand the user a command that had already gone.
        ran_early = "[done]" in screen_text(listener, match).splitlines()
        kitty(listener, "send-text", f"--match={match}", "--stdin", stdin="\r")
        poll(
            "the probe to finish",
            SCREEN_DEADLINE_S,
            lambda: "[done]" in screen_text(listener, match).splitlines(),
        )
        screen = screen_text(listener, match, "all")
    finally:
        kitty(listener, "close-window", f"--match={match}")
    got = "".join(f"{line}\n" for line in screen.splitlines() if re.fullmatch(r"\[[^\]]*\]", line))
    # Fish never draws the comments of a block it shows only the end of; that the command ran
    # with the right arguments is then the proof they came first, since a comment pasted after
    # the closing quote joins the command's last word and `[done]` prints as `[done]#`.
    comments_shown = "# why it's run" in screen and "# second line" in screen
    ok = got == expected and (comments_shown or how == "tail") and not ran_early
    print(
        f"{'ok  ' if ok else 'FAIL'} {'multi-line ' if multiline else ''}"
        f"fish executed -> {got!r}; block shown={how}; "
        f"comments shown={comments_shown}; ran before enter={ran_early}; "
        f"{len(probe)}-character command in a {rows}x{cols} window"
    )
    expect = "the agent window's tab" if kind == SPLIT else "a tab of its own"
    print(f"{'FAIL' if placed is False else 'ok  '} {kind} in {expect}: {placed_words}")
    return ok and placed is not False


def selftest() -> int:
    failures = 0
    for command in SELFTEST_COMMANDS:
        expected = subprocess.run(
            ["bash", "-c", command], capture_output=True, text=True, timeout=10, check=False
        ).stdout
        wrapped = wrap(command, raw=False)
        for shell in ("bash", "fish"):
            if shutil.which(shell) is None:
                print(f"SKIP {shell}: not on PATH")
                continue
            got = subprocess.run(
                [shell, "-c", wrapped], capture_output=True, text=True, timeout=10, check=False
            ).stdout
            ok = got == expected
            failures += not ok
            print(f"{'ok  ' if ok else 'FAIL'} {shell:4} {command!r} -> {got!r}")
    lines = comment_lines(["first reason", "two\nlines"])
    ok = lines == ["# first reason", "# two", "# lines"]
    failures += not ok
    print(f"{'ok  ' if ok else 'FAIL'} comment lines {lines!r}")
    home = os.path.expanduser("~")
    fake = {"py-spy": f"{home}/.local/bin/py-spy", "pacman": "/usr/bin/pacman"}.get
    for command, want in (("sudo py-spy record --pid 1", [("py-spy", f"{home}/.local/bin/py-spy")]),
                          ("sudo -E py-spy dump", [("py-spy", f"{home}/.local/bin/py-spy")]),
                          (f"sudo {home}/.local/bin/py-spy dump", []),
                          ("sudo pacman -Syu", []), ("py-spy dump", [])):
        got = sudo_home_programs(command, which=fake)
        ok = got == want
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'} sudo of a home program {command!r} -> {got!r}")
    for command, want in (
        ("gh pr ready 681 && gh pr checks 681 --watch && gh pr merge 681 --merge",
         ["gh pr ready 681", "gh pr checks 681 --watch", "gh pr merge 681 --merge"]),
        ("gh pr ready 681 --repo o/r && gh pr merge 681 -R o/r --merge", []),
        ("gh pr merge 681 --repo=o/r", []),
        ("gh issue view 3; gh run watch 9 | tail", ["gh issue view 3", "gh run watch 9"]),
        ("gh auth status", []), ("git push origin x", []),
    ):
        got = gh_without_repo(command)
        ok = got == want
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'} gh without --repo {command!r} -> {got!r}")
    merge_only = {"allow_merge_commit": True, "allow_squash_merge": False, "allow_rebase_merge": False}
    for command, settings, want in (
        ("gh pr ready 685 --repo o/r && gh pr merge 685 --repo o/r --squash --delete-branch",
         merge_only, 1),
        ("gh pr merge 685 -R o/r -r", merge_only, 1),
        ("gh pr merge 685 --repo=o/r --merge --delete-branch", merge_only, 0),
        ("gh pr merge 685 --repo o/r --squash", None, 0),
        ("gh pr merge 685 --repo o/r --squash", dict(merge_only, allow_squash_merge=True), 0),
        ("gh pr view 685 --repo o/r --json state", merge_only, 0),
    ):
        got = gh_merge_refused(command, settings=lambda repo, s=settings: s if repo == "o/r" else None)
        ok = len(got) == want
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'} merge method {command!r} -> {got!r}")
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        for command, code in (("echo out", 0), ("echo err >&2; exit 3", 3)):
            status = os.path.join(d, f"s{code}")
            for shell in ("bash", "fish"):
                if os.path.exists(status):
                    os.remove(status)
                subprocess.run([shell, "-c", wrap(with_status(command, status), raw=False)],
                               capture_output=True, text=True, timeout=10, check=False)
                lines = open(status).read().splitlines() if os.path.exists(status) else []
                ok = (len(lines) == 3 and lines[0].startswith("started ") and lines[1] in ("out", "err")
                      and lines[2].startswith(f"exit={code} "))
                failures += not ok
                print(f"{'ok  ' if ok else 'FAIL'} {shell:4} status file of {command!r} -> {lines!r}")
    failures += command_file_selftest()
    failures += tall_block_selftest()
    failures += failed_paste_selftest()
    failures += placement_selftest()
    failures += watch_selftest()
    print("selftest:", "PASS" if failures == 0 else f"{failures} FAILED")
    return 0 if failures == 0 else 1


def sudo_home_programs(command: str, which=shutil.which) -> list[tuple[str, str]]:
    """(name, path) of each program `command` runs under `sudo` by a bare name that resolves only
    under the home directory: sudo runs with its own secure_path, which holds no `~/.local/bin`, so
    the user's tab answers "command not found" after the password (2026-11-17, `sudo py-spy`)."""
    home = os.path.expanduser("~") + os.sep
    out = []
    for name in re.findall(r"\bsudo\s+(?:-\S+\s+)*([^\s/'\"=;&|]+)", command):
        path = which(name)
        if path and path.startswith(home):
            out.append((name, path))
    return out


#: gh subcommands that read the repository from the working directory when `--repo` is absent.
GH_REPO_SCOPED = ("pr", "issue", "run", "release", "workflow")


def gh_without_repo(command: str) -> list[str]:
    """Each `gh pr|issue|run|release|workflow` step of `command` that names no `--repo` / `-R`. The
    window's shell starts in `--cwd` (the home directory by default), where gh finds no repository:
    a merge window answered "fatal: not a git repository" on 2026-12-02."""
    out = []
    for step in re.split(r"&&|\|\||[;|\n]", command):
        words = step.split()
        if len(words) >= 2 and words[0] == "gh" and words[1] in GH_REPO_SCOPED:
            if not any(w in ("--repo", "-R") or w.startswith("--repo=") for w in words):
                out.append(" ".join(words))
    return out


#: `gh pr merge` method flags and the repository setting that allows each.
GH_MERGE_METHODS = {"--merge": "allow_merge_commit", "-m": "allow_merge_commit",
                    "--squash": "allow_squash_merge", "-s": "allow_squash_merge",
                    "--rebase": "allow_rebase_merge", "-r": "allow_rebase_merge"}
GH_API_TIMEOUT_S = 15


def repo_merge_settings(repo: str) -> dict | None:
    """The repository's `allow_*` merge settings from the GitHub API, or None when gh cannot say."""
    try:
        done = subprocess.run(["gh", "api", f"repos/{repo}"], capture_output=True, text=True,
                              timeout=GH_API_TIMEOUT_S, check=False)
        data = json.loads(done.stdout) if done.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired, ValueError):
        return None
    return {k: data.get(k) for k in set(GH_MERGE_METHODS.values())} if isinstance(data, dict) else None


def gh_merge_refused(command: str, settings=repo_merge_settings) -> list[str]:
    """Each `gh pr merge` step of `command` whose method its repository does not allow. On
    2026-12-03 a merge window waited 11 minutes of CI and then answered "Squash merges are
    not allowed on this repository", because the command it was handed said `--squash`."""
    out = []
    for step in re.split(r"&&|\|\||[;|\n]", command):
        words = step.split()
        if words[:3] != ["gh", "pr", "merge"]:
            continue
        repo = next((w.split("=", 1)[1] for w in words if w.startswith("--repo=")), None)
        for flag, value in zip(words, words[1:]):
            if flag in ("--repo", "-R"):
                repo = value
        methods = [GH_MERGE_METHODS[w] for w in words if w in GH_MERGE_METHODS]
        allowed = settings(repo) if repo and methods else None
        if allowed and any(allowed.get(m) is False for m in methods):
            out.append(f"{' '.join(words)} (allowed: "
                       + ", ".join(f for f, m in GH_MERGE_METHODS.items()
                                   if f.startswith("--") and allowed.get(m)) + ")")
    return out


def command_file_selftest() -> int:
    """A multi-line `--command-file` runs its lines as bash runs the file, through the bash -c wrap
    in bash and fish, with and without the status file; a one-line file is handed over as before."""
    import tempfile

    failures = 0

    def check(name: str, ok: bool, detail: object = "") -> None:
        nonlocal failures
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'} command file: {name}{'' if ok else f' -> {detail!r}'}")

    home = os.path.expanduser("~")
    want = ["[/tmp/no-such-dir/er-frida-evidence.py]", "[--waive]", "[--crate]", "[er-a]", "[--reason]",
            "[a waiver's reason]", "[two]", "[back\\slash]", f"[{home} is expanded]"]
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "command.sh")
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(SELFTEST_COMMAND_FILE)
        command = read_command_file(path)
        as_file = subprocess.run(["bash", path], capture_output=True, text=True, timeout=10, check=False)
        check("the fixture, run by bash as a file, prints what the case expects",
              as_file.stdout.splitlines() == want, as_file.stdout)
        check("the bash -c argument at the prompt is the file's lines, unjoined",
              shlex.split(wrap(command, raw=False)) == ["bash", "-c", SELFTEST_COMMAND_FILE.strip()],
              wrap(command, raw=False))
        joined = " ".join(SELFTEST_COMMAND_FILE.split("\n")).strip()
        old = subprocess.run(["bash", "-c", joined], capture_output=True, text=True, timeout=10, check=False)
        check("the lines joined by spaces, as they used to be, do not print the same",
              old.stdout.splitlines() != want, old.stdout)
        for shell in ("bash", "fish"):
            if shutil.which(shell) is None:
                print(f"SKIP {shell}: not on PATH")
                continue
            got = subprocess.run([shell, "-c", wrap(command, raw=False)], capture_output=True, text=True,
                                 timeout=10, check=False).stdout
            check(f"{shell} runs the wrapped lines as bash runs the file", got.splitlines() == want, got)
            for name, body, code in (("ends in a comment line", command, 0),
                                     ("ends in a failing line", command + "\necho last; false", 1)):
                status = os.path.join(d, f"status-{shell}-{code}")
                subprocess.run([shell, "-c", wrap(with_status(body, status), raw=False)],
                               capture_output=True, text=True, timeout=10, check=False)
                lines = open(status).read().splitlines() if os.path.exists(status) else []
                body_want = want + (["last"] if code else [])
                check(f"{shell} status file of a file that {name}",
                      len(lines) == len(body_want) + 2 and lines[0].startswith("started ")
                      and lines[1:-1] == body_want and lines[-1].startswith(f"exit={code} "), lines)
        one = os.path.join(d, "one.sh")
        with open(one, "w", encoding="utf-8") as handle:
            handle.write("git -C /x push -u origin fix/y\n")
        single = read_command_file(one)
        check("a one-line file reads as the one command, the status wrap unchanged",
              single == "git -C /x push -u origin fix/y" and wrap(single, raw=False)
              == "bash -c 'git -C /x push -u origin fix/y'"
              and "; ( git -C /x push -u origin fix/y ) 2>&1 | tee -a " in with_status(single, "/s"),
              (single, with_status(single, "/s")))
    check("a gh step on a later line without --repo is found",
          gh_without_repo("gh pr view 3 --repo o/r\ngh pr merge 4 --merge") == ["gh pr merge 4 --merge"],
          gh_without_repo("gh pr view 3 --repo o/r\ngh pr merge 4 --merge"))
    return failures


def tall_block_selftest() -> int:
    """A push command with a status file in a 6-row, 57-column split, as on 2026-11-26, soft-wrapped
    at the width under fish's prompt and continuation indent, read back three ways:

      * scrolled: the whole block drawn, its start scrolled into the scrollback -- found "whole",
        and not in the visible rows alone, or the case no longer covers a block taller than them;
      * fish's tall view: only the block's last rows drawn anywhere -- found "tail";
      * start eaten: the prompt, then only the command -- found neither way. Here the remainder
        fits in a taller window; one that is still taller than the window reads as "tail", which
        is why `paste_and_confirm` sees the comments before it pastes the command.
    """
    rows, cols = 6, 57
    status = "/tmp/claude-1000/-home-banon-projects-er-mods-rs/session/scratchpad/push-status.txt"
    command = with_status("git -C /home/banon/projects/er-mods-rs/.claude/worktrees/agent-0123456789abcdef0 "
                          "push -u origin fix/kitty-user-command-screen-check", status)
    comments = comment_lines(["The agent may not push; this publishes fix/kitty-user-command-screen-check."])
    prompt_text = wrap(command, raw=False)

    def rows_of(*shown: str) -> list[str]:
        return [chunk for line in shown for chunk in (line[i:i + cols] for i in range(0, len(line), cols))]

    prompt = "\xa0banon\xa0/\xa0tmp\xa0"
    scrolled = rows_of("fastfetch output", prompt + comments[0], " " * 19 + prompt_text)
    tall = rows_of(" " * 19 + prompt_text)[-rows:]

    def read(lines: list[str], height: int) -> str | None:
        """What `pasted_landed` makes of a window `height` rows tall showing `lines`."""
        if block_shown("\n".join(lines), comments, prompt_text):
            return "whole"
        return "tail" if tail_fills_screen("\n".join(lines[-height:]), comments, prompt_text) else None

    failures = 0
    for name, lines, height, want in (
        ("scrolled", scrolled, rows, "whole"),
        ("tall view", tall, rows, "tail"),
        ("start eaten", rows_of("fastfetch output", prompt + prompt_text), 4 * rows, None),
    ):
        got = read(lines, height)
        ok = got == want and (name != "scrolled" or (len(lines) > rows and not block_shown(
            "\n".join(lines[-rows:]), comments, prompt_text)))
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'} {len(prompt_text)}-character command, {name}, {len(lines)} rows "
              f"in a {height}x{cols} window -> {got}")
    return failures


def failed_paste_selftest() -> int:
    """A paste that never shows whole closes its window and says nothing was handed over."""
    calls: list[tuple] = []
    saved = {name: globals()[name] for name in ("paste_into", "kitty", "screen_text", "SCREEN_DEADLINE_S")}
    globals().update(
        paste_into=lambda listener, match, text: calls.append(("paste", match)),
        kitty=lambda listener, *argv, stdin=None: calls.append(("kitty",) + argv) or "",
        screen_text=lambda listener, match, extent="screen": "\xa0banon\xa0~\xa0n3 /cut/command && true'",
        SCREEN_DEADLINE_S=0.0,
    )
    try:
        paste_and_confirm("tcp:x", "id:139", ["# why"], "bash -c 'python3 /long/command && true'")
        message = ""
    except SystemExit as stop:
        message = str(stop)
    finally:
        globals().update(saved)
    failures = 0
    for name, ok in (
        ("the failed window is closed", ("kitty", "close-window", "--match=id:139") in calls),
        ("the message says nothing was handed over", message.startswith("NOT HANDED OVER")),
        ("the message shows what the window held", "n3 /cut/command" in message),
    ):
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'} failed paste: {name}")
    return failures


def watch_selftest() -> int:
    """The receivers printed for a status file and a GitHub-changing command, run for real."""
    import io
    import tempfile

    failures = 0

    def check(name: str, ok: bool, detail: object = "") -> None:
        nonlocal failures
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'} watch: {name}{'' if ok else f' -> {detail!r}'}")

    with tempfile.TemporaryDirectory() as d:
        status = os.path.join(d, "merge 676.status")
        monitor = monitor_command(status)
        # The Monitor guard's two checks, in Python spelling: the throttle ends it, no bare grep.
        throttled = re.compile(r"\|[ \t]*(uv run [^|]*)?python3?[ \t]+[^| \t]*scripts/monitor-throttle"
                               r"\.py([ \t]+[1-9][0-9]+(\.[0-9]+)?)?[ \t]*$")
        bare_grep = re.compile(r"\|&?[ \t]*(stdbuf([ \t]+-\S+)+[ \t]+)?[ef]?grep([ \t]|$)")
        check("the Monitor ends in the throttle the guard requires", bool(throttled.search(monitor)), monitor)
        check("the Monitor has no bare grep stage", not bare_grep.search(monitor), monitor)

        # A re-arm after the command ended: the lines are already written, and the follower still
        # passes both and returns.
        with open(status, "w", encoding="utf-8") as handle:
            handle.write("started 13:32:55\nRefreshing checks status\nstage / x\tfail\t0\nexit=0 13:46:35\n")
        out = io.StringIO()
        code = follow(status, out=out, deadline_s=3.0)
        check("a re-arm sees started and exit= already written",
              code == 0 and out.getvalue().splitlines() == ["started 13:32:55", "exit=0 13:46:35"],
              (code, out.getvalue()))

        # Live: the printed Monitor, armed before the user presses enter (the file does not exist
        # yet), then the pasted command's own status wrapper, run through bash.
        live = os.path.join(d, "live.status")
        watcher = subprocess.Popen(["bash", "-c", monitor_command(live)], stdout=subprocess.PIPE, text=True)
        subprocess.run(["bash", "-c", with_status("echo hello; sleep 1; echo a fail line; exit 3", live)],
                       capture_output=True, timeout=20, check=False)
        try:
            got, _ = watcher.communicate(timeout=8)
        except subprocess.TimeoutExpired:
            watcher.kill()
            got, _ = watcher.communicate()
            got = f"(still running after 8 s) {got}"
        lines = got.splitlines() if isinstance(got, str) else []
        check("the printed Monitor delivers started and exit=3 and then ends",
              len(lines) == 2 and lines[0].startswith("started ") and lines[1].startswith("exit=3 "), got)

    polls = github_polls("gh pr ready 676 --repo Banon-Labs/er-mods-rs && gh pr checks 676 --repo "
                         "Banon-Labs/er-mods-rs --watch && gh pr merge 676 --repo Banon-Labs/er-mods-rs --merge")
    check("the #676 hand-over polls #676 until it is no longer open",
          len(polls) == 1 and polls[0]["pr"] == "676" and polls[0]["verb"] == "merge"
          and polls[0]["command"].startswith("until s=$(gh pr view 676 --repo Banon-Labs/er-mods-rs "
                                             "--json state -q .state) && [ \"$s\" != OPEN ]"), polls)
    polls = github_polls("gh pr ready https://github.com/Banon-Labs/cupcake-config/pull/9")
    check("a ready by URL polls isDraft on that repository",
          len(polls) == 1 and polls[0]["repo"] == "Banon-Labs/cupcake-config"
          and "gh pr view 9 --repo Banon-Labs/cupcake-config --json isDraft" in polls[0]["command"], polls)
    check("a command that changes no PR needs no poll",
          github_polls("gh pr checks 676 --watch; gh pr view 676") == [], github_polls("gh pr view 676"))
    return failures


def placement_selftest() -> int:
    """The launch options for a split with and without `$KITTY_WINDOW_ID`, and for a tab."""
    saved = os.environ.get("KITTY_WINDOW_ID")
    cases = [
        ("7", SPLIT, ["--type=window", "--location=split", "--window-title=t",
                      "--match=window_id:7", "--next-to=id:7"], "the agent's tab, next to window 7"),
        (None, SPLIT, ["--type=window", "--location=split", "--window-title=t"], "the focused tab"),
        ("7", TAB, ["--type=tab", "--tab-title=t"], "a new tab"),
    ]
    failures = 0
    try:
        for env, kind, want_argv, want_words in cases:
            if env is None:
                os.environ.pop("KITTY_WINDOW_ID", None)
            else:
                os.environ["KITTY_WINDOW_ID"] = env
            got_argv, words = placement(kind, "t")
            ok = got_argv == want_argv and words.startswith(want_words)
            failures += not ok
            print(f"{'ok  ' if ok else 'FAIL'} {kind} with KITTY_WINDOW_ID={env} -> {got_argv} ({words})")
    finally:
        if saved is None:
            os.environ.pop("KITTY_WINDOW_ID", None)
        else:
            os.environ["KITTY_WINDOW_ID"] = saved
    return failures


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Open a kitty split with a command pre-pasted (not run) under a '# why' comment."
    )
    parser.add_argument("--title", help="window title (the tab title with --tab)")
    parser.add_argument(
        "--tab",
        action="store_true",
        help="open a new tab instead of a split in the agent's own tab",
    )
    parser.add_argument(
        "--why",
        action="append",
        default=[],
        help="a reason line for the comment block; repeat for more lines (required)",
    )
    parser.add_argument("--cwd", default=os.path.expanduser("~"), help="the shell's working directory")
    parser.add_argument(
        "--command-file",
        help="read the command from this file instead of after --; for commands long enough that "
        "the policy engine runs out of memory evaluating the call that carries them",
    )
    parser.add_argument(
        "--status-file",
        help="append a 'started' line, the command's output and an 'exit=<code>' line to this file "
        "(emptied when the window opens), for a Monitor to follow from the moment the user presses "
        "enter; the Monitor command to arm is printed after the window opens",
    )
    parser.add_argument("--raw", action="store_true", help="paste the command as is, without bash -c")
    parser.add_argument("--dry-run", action="store_true", help="print what would be sent and exit")
    parser.add_argument("--selftest", action="store_true", help="check the quoting in bash and fish")
    parser.add_argument(
        "--live-selftest",
        action="store_true",
        help="open a real fish window the way a handed-over one is opened, and check what fish ran "
        "and which tab it landed in",
    )
    parser.add_argument(
        "--consume",
        type=int,
        metavar="WINDOW_ID",
        help="print all a handed-over window shows, then close it; refuses while its command runs",
    )
    parser.add_argument(
        "--follow",
        metavar="STATUS_FILE",
        help="print the 'started' and 'exit=' lines of a status file from its first byte as they are "
        "written, and exit after 'exit='; the source stage of the Monitor --watch-command prints",
    )
    parser.add_argument(
        "--watch-command",
        metavar="STATUS_FILE",
        help="print the receivers for a status file and exit: the Monitor command, and, with the "
        "handed-over command after -- or in --command-file, a GitHub poll per PR it changes",
    )
    parser.add_argument("command", nargs="*", help="the command, after --")
    args = parser.parse_args(argv)
    kind = TAB if args.tab else SPLIT

    if args.follow:
        return follow(args.follow)
    if args.watch_command:
        given = ""
        if args.command_file:
            given = read_command_file(args.command_file)
        arm = receivers(args.watch_command, given or " ".join(args.command))
        print_receivers(arm)
        return 0
    if args.consume is not None:
        return consume(args.consume)
    if args.selftest:
        return selftest()
    if args.live_selftest:
        return live_selftest(kind)
    if args.command_file and args.command:
        parser.error("give the command after -- or in --command-file, not both")
    if args.command_file:
        command = read_command_file(args.command_file)
    else:
        command = " ".join(args.command).strip()
    if not command:
        parser.error("a command is required, after -- or in --command-file")
    if not args.why:
        parser.error("--why is required: the window must say why the command should be run")
    if not args.title:
        parser.error("--title is required")
    for name, path in sudo_home_programs(command):
        parser.error(f"sudo runs {name!r} with its own PATH, which holds no {os.path.dirname(path)}: "
                     f"spell it {path}")
    missing = gh_without_repo(command)
    if missing:
        parser.error(f"the window's shell starts in {args.cwd}, where gh finds no repository; give "
                     f"--repo <owner>/<repo> to: {'; '.join(missing)}")
    refused = gh_merge_refused(command)
    if refused:
        parser.error(f"the repository does not allow that merge method: {'; '.join(refused)}")

    arm = receivers(args.status_file, command)
    if args.status_file:
        if args.raw:
            parser.error("--status-file needs the bash -c wrapping; drop --raw")
        command = with_status(command, os.path.abspath(args.status_file))
    comments = comment_lines(args.why)
    prompt_text = wrap(command, args.raw)
    if args.dry_run:
        where_argv, where = placement(kind, args.title)
        print(f"# kitty @ launch {shlex.join([*where_argv, f'--cwd={args.cwd}'])}  ({kind}: {where})")
        print("\n".join([*comments, prompt_text]))
        print_receivers(arm)
        return 0
    if args.status_file:
        # Emptied, so what the follower reads from the first byte, and the `exit=` the Stop guard
        # looks for, are this hand-over's and not a reused path's last run.
        os.makedirs(os.path.dirname(os.path.abspath(args.status_file)), exist_ok=True)
        open(os.path.abspath(args.status_file), "w", encoding="utf-8").close()
    return open_window(args.title, args.cwd, comments, prompt_text, kind, arm)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
