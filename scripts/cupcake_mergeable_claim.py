#!/usr/bin/env python3
"""The `last_assistant_mergeable_claim` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_mergeable_claim.sh

That file's header says why the signal exists. Its bash prelude reads the CI verdict of the
current branch's PR (`gh pr checks` through `cupcake_ci_running_claim.py --ci-verdict`) into
CUPCAKE_SIGNAL_CI_VERDICT before the runner starts; `stop_signal` reads the transcript and prints
`MERGEABLECLAIM:<0|1>:<verdict>` for the closing prose run of a turn that ended on it, or nothing.
Tested through the signal by `cupcake_ci_running_claim.py --selftest`, which runs it with stub gh
and git on `PATH`.
"""
from __future__ import annotations

import os
import re

# The word itself, however it is spelled or emphasised, plus the paraphrase that carries the same
# claim without it. "not mergeable" / "no longer mergeable" are the honest report and are excluded.
CLAIM_RE = re.compile(
    r"(?<!not\s)(?<!isn't\s)(?<!is\snot\s)\bmerge-?able\b"
    r"|\bready\s+to\s+merge\b"
    r"|\bsafe\s+to\s+merge\b"
    r"|\bthe\s+conflicts?\s+(?:are|is)\s+gone\b",
    re.IGNORECASE,
)
NEGATED_RE = re.compile(
    r"\b(?:not|never|isn't|is\s+not|no\s+longer|un)\s*merge-?able\b"
    r"|\bmerge-?able\s+(?:is|was)\s+(?:false|no)\b",
    re.IGNORECASE,
)


def stop_signal(hook) -> None:
    # A turn that kept working past its last prose did not end on that prose.
    turn = hook.closing_turn()
    if turn is None:
        return
    text = turn.text_runs[-1]

    # Quoted spans and code fences are how a policy's own wording, a log line, or `gh` output gets
    # reproduced. Reporting what a tool printed is not the same as adopting it as the verdict.
    scrubbed = re.sub(r"```.*?```", " ", text, flags=re.DOTALL)
    scrubbed = re.sub(r"`[^`]*`", " ", scrubbed)
    scrubbed = re.sub(r'"[^"]*"', " ", scrubbed)

    claimed = 0
    if CLAIM_RE.search(scrubbed) and not NEGATED_RE.search(scrubbed):
        claimed = 1

    print("MERGEABLECLAIM:%d:%s" % (claimed, os.environ.get("CUPCAKE_SIGNAL_CI_VERDICT", "UNKNOWN")))
