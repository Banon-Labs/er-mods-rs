#!/usr/bin/env bash
# Cupcake signal: last_assistant_inline_user_command
#
# Emits `INLINEUSERCOMMAND:<detail>` when the closing prose of the last assistant turn carries a
# fenced code block whose info string names a shell language. Empty otherwise (fail-open).
#
# User directive 2026-10-13, in their words: "Update your standing order so that instead of
# providing me inline bash, you open a kitty tab for each inline bash block you want me to run,
# pre-pasted, with a comment block at the top saying why it should be ran".
#
# The replacement is scripts/kitty-user-command.py, which types the command into a focused kitty
# tab without submitting it, under a `#` comment block. A shell-fenced block in the closing
# message is the thing that helper exists to replace, so its presence is the whole signal: a
# command the user is meant to run belongs in a tab, and a record of a command the agent already
# ran is already in the tool output.
#
# What counts, line by line, the way a CommonMark renderer reads it:
#   * an opening fence -- three or more backticks or tildes, after any indentation or blockquote
#     markers (a fence inside a list item is indented) -- whose info string's first word is a
#     shell language: bash, sh, shell, zsh, fish, ksh, dash, ash, csh, tcsh, console,
#     shell-session, shellsession, sh-session, bash-session. Case-insensitive, and `{.bash}` /
#     `{bash}` spellings are read as bash;
#   * an opener that never closes (an interrupted turn) still counts -- the opener is on screen.
# What does not:
#   * fences in any other language (rust, text, json, toml) and fences with no info string;
#   * inline code, single or triple backticks, because a backtick fence's info string may not
#     contain a backtick, so ```git push``` on one line is inline code, not a fence;
#   * a fence-looking line inside another open fence (a ````markdown block quoting a ```bash
#     example), since only a bare fence of the same character and at least the same length
#     closes the outer one.
#
# Only the closing prose run is scanned (`Turn.text_runs[-1]`, contiguous text with no tool call
# after it), so a block written mid-turn and followed by work is not judged here.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_inline_user_command.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_inline_user_command stop_signal 2>/dev/null || true
