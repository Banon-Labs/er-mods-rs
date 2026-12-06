#!/usr/bin/env bash
# Cupcake signal: last_assistant_markdown_rule
#
# Emits one facts line when the most recently completed assistant turn closed on a message that calls
# text in a markdown file a rule ("The rule is now in docs/agents/runtime-evidence.md", "AGENTS.md
# now carries the same rule"):
#
#   MDRULE|referent=..|sentence=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal). User correction 2026-11-11:
# "This is probably the 100th time I've told you that its logically inconsistent to use the word rule
# in reference to markdown files". The classification and its history live in
# `scripts/cupcake_markdown_rule.py` (`--selftest`, `--replay`); transcript discovery and turn
# bucketing come from `scripts/cupcake_turn_scan.py`, as for the other Stop signals.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_markdown_rule stop_signal 2>/dev/null || true
