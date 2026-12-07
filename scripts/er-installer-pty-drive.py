#!/usr/bin/env python3
"""Drive `er-installer`'s interactive parts over a real pseudo-terminal, and check what they did.

Why a pty is the only way to test these
---------------------------------------
The game-directory prompt and the `--configure` settings walkthrough both run only when standard
input is a terminal, and that gate is deliberate: asking a question of a pipe either hangs the
script on the other end or gets answered by whatever the pipe held next, and a run whose mods came
from `--select` is being scripted, so stopping it to ask about 118 settings would hang it. The same
gate makes both invisible to an ordinary piped run, so the only way to exercise them is to give the
process a terminal and type into it.

The prompt checks, in one run: that discovery failing prints where it looked, that the prompt
appears, that a wrong answer is refused with a reason and asked again, that a path pasted with
the quotation marks Explorer's "Copy as path" adds is accepted, and that the word `quit` leaves.

The settings checks: that an existing settings file is offered rather than replaced, that a typed
value lands in the file in the quoting that file uses, that every comment in it survives the edit,
that a key inside a `[table]` is written in that table, and that a missing file is created from
the owning DLL's own text. The keys sent are the editor's: `j`/`k` move, Enter opens the
highlighted setting for a typed value, `n` moves to the next file, `q` stops asking. Arrow keys are
deliberately not used -- measured 2026-09-19, Wine's console accepts
`ENABLE_VIRTUAL_TERMINAL_INPUT` and then does not emit the escape sequences, so `j`/`k` is the
binding that works everywhere.

Usage:

    python3 scripts/er-installer-pty-drive.py --selftest [prompt|configure]
    python3 scripts/er-installer-pty-drive.py --exe target/debug/er-installer --selftest
    python3 scripts/er-installer-pty-drive.py --exe target/debug/er-installer \\
        --home /tmp/empty-home 'C:\\somewhere\\wrong' '"/real/path/Game"'

`--selftest` builds its own Steam-shaped and stub game directories under a temporary root, so it
needs nothing but a built binary; with no mode it runs both. It builds one with cargo if `--exe`
is not given. Given `--home` and answers instead, it types the answers at the game-directory
prompt and prints what the terminal showed.
"""

import argparse
import os
import pty
import select
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

# The prompt the prompt mode answers, and the longest a run may take. Both are generous: the
# binary does no work between prompts or keystrokes, so anything near these means it is stuck
# rather than slow.
PROMPT = b"Elden Ring folder: "
PROMPT_RUN_TIMEOUT_SECONDS = 20
SETTLE_SECONDS = 0.2
CONFIGURE_RUN_TIMEOUT_SECONDS = 25
KEY_DELAY_SECONDS = 0.25

# The repo's hard cap on any agent-run subprocess. An incremental build of one small crate is
# well under a second; a cold one is not, and is told to build separately rather than wait.
BUILD_TIMEOUT_SECONDS = 30


def run_pty(exe: Path, argv: list[str], env: dict, timeout: float, poll: float, feed) -> tuple[str, int]:
    """Run `exe argv` under a fresh pty until it exits or `timeout` passes.

    `feed(captured)` is called after every read with everything the terminal has shown so far,
    and returns the bytes to type now, or None. Returns the terminal's text and the wait status.
    """
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(str(exe), [str(exe), *argv], env)

    captured = bytearray()
    deadline = time.time() + timeout
    while time.time() < deadline:
        ready, _, _ = select.select([fd], [], [], poll)
        if ready:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                break
            if not chunk:
                break
            captured += chunk
        typed = feed(captured)
        if typed:
            os.write(fd, typed)

    os.close(fd)
    _, status = os.waitpid(pid, 0)
    return captured.decode(errors="replace"), status


def clean_env(home: Path, term: str) -> dict:
    """The run's environment: `home` as `HOME`, and no `ME3_STEAM_DIR` to steer discovery.

    A stray `ME3_STEAM_DIR` on the developer's machine would point discovery at their real install.
    """
    env = dict(os.environ)
    env["HOME"] = str(home)
    env.pop("ME3_STEAM_DIR", None)
    env["TERM"] = term
    return env


# --- the game-directory prompt ----------------------------------------------------------------


def run_with_answers(exe: Path, home: Path, answers: list[str]) -> tuple[str, int]:
    """Run the installer with `home` as the player's home, typing `answers` at each prompt."""
    pending = list(answers)
    answered_at = [0.0]

    def feed(captured: bytearray):
        if pending and captured.endswith(PROMPT) and time.time() - answered_at[0] > SETTLE_SECONDS:
            answered_at[0] = time.time()
            return pending.pop(0).encode() + b"\r"
        return None

    # The full-screen picker is never reached here (`--none` chooses the whole set), but a dumb
    # terminal keeps the output plain if that ever changes.
    output, status = run_pty(exe, ["--dry-run", "--none"], clean_env(home, "dumb"),
                             PROMPT_RUN_TIMEOUT_SECONDS, 0.4, feed)
    if pending:
        raise SystemExit(f"the prompt never came back for: {pending}")
    return output, status


def steam_tree(root: Path, install_dir: str) -> Path:
    """A Steam-shaped directory holding a stub game, and the `Game` directory inside it."""
    game = root / "steamapps" / "common" / install_dir / "Game"
    game.mkdir(parents=True, exist_ok=True)
    (game / "eldenring.exe").write_bytes(b"stub")
    return game


def selftest_prompt(exe: Path) -> list[str]:
    failures = []
    with tempfile.TemporaryDirectory(prefix="er-installer-prompt-") as temporary:
        root = Path(temporary)
        empty_home = root / "home"
        empty_home.mkdir()
        game = steam_tree(root / "library", "ELDEN RING")

        # A wrong answer, then the right one with the quotes Explorer adds.
        output, status = run_with_answers(
            exe, empty_home, [str(root / "nowhere"), f'"{game}"']
        )
        checks = {
            "says where it looked": "Could not find Elden Ring. Looked in:" in output,
            "asks for the folder": "Elden Ring folder:" in output,
            "names Copy as path": "Copy as path" in output,
            "refuses the wrong folder": "does not hold eldenring.exe" in output,
            "accepts the quoted path": f"Elden Ring: {game}" in output,
            "exits cleanly": status == 0,
        }
        for name, passed in checks.items():
            if not passed:
                failures.append(f"{name}: no")

        # Typing the word leaves, and leaving is not a failure.
        output, status = run_with_answers(exe, empty_home, ["quit"])
        if "Nothing installed." not in output:
            failures.append("quit says nothing installed: no")
        if status != 0:
            failures.append(f"quit exits cleanly: no ({status})")
    return failures


# --- the --configure settings walkthrough -----------------------------------------------------


def drive(exe: Path, game: Path, select_list: str, keys: list[str]) -> tuple[str, int]:
    """Run `--configure` under a terminal, sending `keys` in order, and return its output.

    Each entry in `keys` is written as-is, so `"j"` is a keypress and `"lb+rb\\r"` is a typed
    line. They go out on a fixed cadence rather than in response to a prompt: the full-screen
    editor repaints continuously, so there is no stable string to wait for.
    """
    argv = ["--game-dir", str(game), "--dll-dir", str(game.parent / "dlls"),
            "--select", select_list, "--configure"]
    pending = list(keys)
    next_key_at = [time.time() + KEY_DELAY_SECONDS]

    def feed(_captured: bytearray):
        if pending and time.time() >= next_key_at[0]:
            next_key_at[0] = time.time() + KEY_DELAY_SECONDS
            return pending.pop(0).encode()
        return None

    output, status = run_pty(exe, argv, clean_env(game.parent, "xterm"),
                             CONFIGURE_RUN_TIMEOUT_SECONDS, 0.1, feed)
    if pending:
        raise SystemExit(f"the run ended with keys unsent: {pending}")
    return output, status


def in_table(text: str, table: str, assignment: str) -> bool:
    """Is `assignment` a line inside `[table]`, and nowhere else in the file?

    Written structurally rather than as a substring match on `"[table]\\nkey = value"`: the
    author's comments sit between a table header and its first key, so adjacency is the wrong
    question. The one that matters is which section the line belongs to, because a top-level
    `mode = ...` and a `[target] mode = ...` are two different settings.
    """
    section = None
    found_in = []
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            section = stripped[1:-1].strip()
        elif stripped == assignment:
            found_in.append(section)
    return found_in == [table]


def stub_game(root: Path, mods: list[str]) -> Path:
    """A stub game directory, with an empty file standing in for each mod's DLL."""
    game = root / "Game"
    game.mkdir(parents=True, exist_ok=True)
    (game / "eldenring.exe").write_bytes(b"stub")
    dlls = root / "dlls"
    dlls.mkdir(exist_ok=True)
    for artifact in mods:
        (dlls / artifact).write_bytes(b"stub")
    return game


def selftest_configure(exe: Path) -> list[str]:
    failures: list[str] = []

    def check(label: str, passed: bool, detail: str = "") -> None:
        if not passed:
            failures.append(f"{label}{': ' + detail if detail else ''}")

    with tempfile.TemporaryDirectory(prefix="er-installer-settings-") as temporary:
        root = Path(temporary)
        game = stub_game(root, ["er_refill_all.dll", "er_inventory_sort.dll"])

        # A settings file that is already there, holding a value the player chose and a comment
        # of their own -- so the run has something in front of it that it must not destroy.
        #
        # One mod per drive, deliberately: the files are offered in catalog order rather than in
        # the order `--select` names them, so a two-mod drive would be typing into whichever
        # file the catalog happens to list first.
        refill = game / "er-refill-all.toml"
        refill.write_text(
            "# er-refill-all settings.\n"
            "# A comment the player wrote themselves.\n"
            'gamepad_hotkey = "select+start"\n'
            "\n"
            "# Whether to refill at once.\n"
            "refill_immediately = true\n",
            encoding="utf-8",
        )
        before = refill.read_text(encoding="utf-8")

        # Enter opens the highlighted row, which on this file is `gamepad_hotkey`; then the
        # value; then `n` to leave the file.
        output, status = drive(exe, game, "er-refill-all", ["\r", "lb+rb\r", "n"])

        check("exits cleanly", status == 0, f"status {status}")
        check("offers the settings", "Settings" in output)
        check("names the existing file", "er-refill-all.toml" in output)
        check("shows the setting being asked about", "gamepad_hotkey" in output)

        edited = refill.read_text(encoding="utf-8")
        check(
            "the typed value landed, in the file's own quoting",
            'gamepad_hotkey = "lb+rb"' in edited,
            edited,
        )
        check(
            "the player's own comment survived",
            "# A comment the player wrote themselves." in edited,
        )
        check(
            "every other line survived",
            "refill_immediately = true" in edited and "# Whether to refill at once." in edited,
        )
        check(
            "nothing was appended twice",
            edited.count("gamepad_hotkey") == 1,
            f"{edited.count('gamepad_hotkey')} mentions",
        )
        check(
            "only the edited line moved",
            [line for line in before.splitlines() if "gamepad_hotkey" not in line]
            == [line for line in edited.splitlines() if "gamepad_hotkey" not in line],
        )

        # A file that is not there yet, quit out of at once: it must still be written, with the
        # owning DLL's own text, because that text is the documentation in the game folder.
        sort_file = game / "er-inventory-sort.toml"
        _, status = drive(exe, game, "er-inventory-sort", ["q"])
        check("exits cleanly after quitting the questions", status == 0, f"status {status}")
        # The biggest file, and the only shape the rows above cannot reach: a key inside a
        # `[table]`, past the first screen of settings. `er-npc-possess.toml` has 58 settings
        # across seven tables, so this is where a cursor that does not line up with the schema,
        # or an upsert that writes a table key at the top level, shows up.
        #
        # Row 5 is `target.mode`, the first key under `[target]`: four `j` presses from the top.
        possess = game / "er-npc-possess.toml"
        (root / "dlls" / "er_npc_possess.dll").write_bytes(b"stub")
        _, status = drive(
            exe, game, "er-npc-possess", ["j", "j", "j", "j", "\r", "chr_id\r", "n"]
        )
        check("exits cleanly on the big file", status == 0, f"status {status}")
        written = possess.read_text(encoding="utf-8") if possess.is_file() else ""
        check(
            "a key inside a table is written inside that table, and only there",
            in_table(written, "target", 'mode = "chr_id"'),
            "\n".join(
                line for line in written.splitlines() if "mode" in line or line.startswith("[")
            ),
        )
        check(
            "and the other tables' keys are untouched",
            'radial = "DPadDown"' in written and 'r1 = "light"' in written,
        )

        created = sort_file.read_text(encoding="utf-8") if sort_file.is_file() else ""
        check("a missing file is still created", bool(created))
        check(
            "with the assignments the DLL ships",
            all(
                f'{key} = "order_of_acquisition"' in created
                for key in ("armaments", "armor", "talismans")
            ),
            created,
        )
        check(
            "and with the comments the DLL writes, which are the documentation in that folder",
            "auto-created next to the game executable" in created
            and "Values: order_of_acquisition" in created,
        )

        if failures:
            # The terminal session itself, on failure only. A walkthrough that did not run
            # cannot be diagnosed from the checks -- they all just say no -- and the reason is
            # always in what the binary printed before it stopped.
            print("--- what the terminal saw ---")
            print(output)
            print("--- end ---")
    return failures


def check_in_table() -> list[str]:
    """`in_table`, offline: the one piece of the configure checks that needs no binary."""
    text = "mode = \"a\"\n[target]\n# comment\nmode = \"chr_id\"\n[other]\nmode = \"b\"\n"
    cases = [
        (in_table(text, "target", 'mode = "chr_id"'), True),
        (in_table(text, "target", 'mode = "a"'), False),
        (in_table(text + '[again]\nmode = "chr_id"\n', "target", 'mode = "chr_id"'), False),
    ]
    return [f"in_table case {i}: no" for i, (got, want) in enumerate(cases) if got != want]


SELFTESTS = {"prompt": selftest_prompt, "configure": selftest_configure}


def selftest(exe: Path, mode: str) -> int:
    failures = check_in_table()
    for name, case in SELFTESTS.items():
        if mode in ("all", name):
            found = case(exe)
            print(f"er-installer-pty-drive {name}: {len(found)} failure(s)")
            failures += [f"{name}: {failure}" for failure in found]
    for failure in failures:
        print(f"  {failure}")
    print(f"er-installer-pty-drive selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def build_exe() -> Path:
    """Build the installer, within the repo's cap on how long any subprocess may run.

    A cold tree can take longer than the cap allows, and the cap is not negotiable, so a
    timeout here says to build first and pass `--exe` rather than raising the number.
    """
    if shutil.which("cargo") is None:
        raise SystemExit("no --exe given and cargo is not on PATH")
    try:
        run = subprocess.run(
            ["cargo", "build", "-p", "er-installer", "--bin", "er-installer"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=BUILD_TIMEOUT_SECONDS,
            check=False,
        )
    except subprocess.TimeoutExpired:
        raise SystemExit(
            f"cargo build did not finish in {BUILD_TIMEOUT_SECONDS}s. Build it yourself and "
            "pass --exe target/debug/er-installer."
        ) from None
    if run.returncode != 0:
        raise SystemExit(f"cargo build -p er-installer failed:\n{run.stderr}")
    return REPO_ROOT / "target" / "debug" / "er-installer"


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--exe", type=Path, help="the installer to drive")
    parser.add_argument("--home", type=Path, help="what a prompt run should see as HOME")
    parser.add_argument("--selftest", nargs="?", const="all", choices=["all", *SELFTESTS],
                        help="run the checks: both, or only prompt or configure")
    parser.add_argument("answers", nargs="*", help="what to type at each prompt, in order")
    arguments = parser.parse_args()
    if not arguments.selftest and arguments.home is None:
        parser.error("give --selftest, or --home and the answers to type at the prompt")

    exe = (arguments.exe or build_exe()).resolve()
    if not exe.is_file():
        parser.error(f"{exe} is not there -- build it with cargo build -p er-installer")

    if arguments.selftest:
        return selftest(exe, arguments.selftest)
    output, status = run_with_answers(exe, arguments.home, arguments.answers)
    sys.stdout.write(output)
    print(f"\n[exit status {status}]")
    return 0 if status == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
