#!/usr/bin/env python3
"""The `last_assistant_inline_user_command` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_inline_user_command.sh

That file's header says why the signal exists and what it prints. `stop_signal` walks the fences of
the closing prose run of the last turn that said something and prints
`INLINEUSERCOMMAND:<detail>` when one or more of them is fenced as a shell, or nothing. Tested
through the signal by scripts/test-inline-user-command-signal.py.
"""
from __future__ import annotations

import re
import sys

SHELL_LANGS = frozenset({
    "bash", "sh", "shell", "zsh", "fish", "ksh", "dash", "ash", "csh", "tcsh",
    "console", "shell-session", "shellsession", "sh-session", "bash-session",
})

# Indentation and blockquote markers, then the fence run, then the info string.
FENCE_RE = re.compile(r"^[ \t]*(?:>[ \t]*)*(`{3,}|~{3,})(.*)$")
LANG_RE = re.compile(r"\{?\s*\.?([A-Za-z0-9_+-]+)")


def lang_of(info):
    m = LANG_RE.match(info.strip())
    return m.group(1).lower() if m else ""


def shell_fences(closing):
    """[lang, first non-empty content line or ""] for each shell-fenced block, in order."""
    found = []          # [lang, first non-empty content line or ""]
    open_fence = None   # (char, length) of the fence currently open
    capture = None      # the entry in `found` still waiting for its first content line
    for line in closing.splitlines():
        m = FENCE_RE.match(line)
        if open_fence is None:
            if not m:
                continue
            fence, info = m.group(1), m.group(2)
            if fence[0] == "`" and "`" in info:
                continue  # inline code that happens to start a line
            open_fence = (fence[0], len(fence))
            lang = lang_of(info)
            if lang in SHELL_LANGS:
                found.append([lang, ""])
                capture = found[-1]
            continue
        if m and m.group(1)[0] == open_fence[0] and len(m.group(1)) >= open_fence[1] \
                and not m.group(2).strip():
            open_fence = None
            capture = None
            continue
        if capture is not None and line.strip():
            capture[1] = re.sub(r"^[ \t]*(?:>[ \t]*)*", "", line).strip()
            capture = None
    return found


def stop_signal(hook) -> None:
    turn = hook.turn
    if turn is None or not turn.text_runs:
        return
    found = shell_fences(turn.text_runs[-1])
    if not found:
        return
    lang, first = found[0]
    count = len(found)
    noun = "a shell-fenced block" if count == 1 else f"{count} shell-fenced blocks"
    detail = f"{noun}, the first fenced as {lang}"
    if first:
        detail += f", opening with: {first[:200]}"
    sys.stdout.write("INLINEUSERCOMMAND:" + detail)
