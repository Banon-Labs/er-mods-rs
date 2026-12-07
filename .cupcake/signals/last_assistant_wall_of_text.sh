#!/usr/bin/env bash
# Cupcake signal: last_assistant_wall_of_text
#
# Consumed by:
#   * wall_of_text (UserPromptSubmit): injects an invisible, measured one-paragraph correction into
#     the next turn's context when the previous turn's answer ran past one paragraph.
#
# Why this exists (user directive 2026-08-21, stated absolutely):
#   "I'll never. Repeat: Never read more than a single paragraph of response text from you.
#    Everything else is a skim."
# Every word past the first paragraph is not merely unwanted -- it is UNREAD. Prose the user skims is
# worse than no prose, because the agent believes it has communicated when it has not, and any
# caveat, blocker or correction buried past paragraph one has effectively been withheld.
#
# Why it no longer feeds a Stop HALT (2026-08-22, user: "That stop hook is not working if 1) I see it
# and 2) it doesn't prevent you from spewing information."). Both halves were correct and both are
# structural, not tuning problems:
#   1. Claude Code renders every Stop-hook verdict into the user's transcript. A blocking `reason`
#      becomes `stop_hook_summary.hookErrors` and prints as "Stop hook error: <reason>";
#      `hookSpecificOutput.additionalContext` becomes `hookAdditionalContext` and prints as "Stop hook
#      feedback: <text>". There is no agent-only channel at Stop, so the scolding was unavoidable.
#   2. Stop fires after the answer has been streamed to the terminal. Blocking cannot unsend it; it
#      only adds a rewrite, so the user read the long version and the scolding and the short version
#      -- three times the reading, from a guard whose whole purpose is less reading.
# UserPromptSubmit `additionalContext` has neither problem: it lands in the hidden-attachment set
# (`hook_additional_context`) that the REPL filters out of the rendered message list, and it arrives
# before the next answer is written. So this signal now measures the turn that just ended in order to
# constrain the turn about to start.
#
# What counts as a PARAGRAPH: `scripts/cupcake_turn_scan.prose_paragraphs` owns that, so the signal,
# its regression test and the false-positive audit cannot drift into three different answers. Fenced
# code (closed or left open), tables, list items and their continuations, headings, rules, a
# caption line introducing structure, and a line holding only a handed reply phrase
# (`cupcake_turn_scan.HANDED_REPLY_LINE_RE`, since 2026-11-11) are all structure, not prose: the
# objection is to reading, and those are scanned.
#
# What is MEASURED: the longest contiguous run of prose -- text blocks with no tool call between them
# -- not the turn's prose summed together. Summing was the guard's worst false positive: a tool-heavy
# turn emits a one-line preamble before each call, and eleven of those scored identically to an
# eleven-paragraph essay. Measured over six real transcripts (179 turns with prose),
# `scripts/cupcake_replay.py paragraphs` puts 15 turns in exactly that class.
#
# The word arm (merged here 2026-12-05 from the separate last_assistant_prose_words signal, which
# read the same transcript and walked the same runs). A paragraph count of 1 passes the paragraph arm
# unconditionally. On 2026-09-03 a single 281-word paragraph carried four separate subjects and
# ended with a pronoun; the user answered "it", there was no unique antecedent, and the agent could
# not resolve its own sentence. Their words: "If a user says it, and you have more than one subject
# it could apply to, that is a problem with your prose being overloaded." Subjects arrive at a
# roughly fixed rate per word, so the word count of the same longest run is measured too.
#
# Its budget, 60 words (`CUPCAKE_PROSE_WORD_BUDGET`), is measured, not guessed. Over 113 prose runs
# in the session that prompted it the median was 20 words and the mean 61; every run the user
# objected to sat at 228-323. A first budget of 120 ("between the two populations") only moved the
# next answers to 110-130 words, and the user objected again in the same terms; 60 is the length the
# agent already writes when it is not padding, room for one answer and its proof.
#
# Emits, a line each and empty when clean:
#   WALLOFTEXT:<paragraph count>:<first 60 chars of the offending run>
#   PROSEWORDS:<word count>:<first 60 chars of the wordiest run>
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
# The hook event on stdin names this session's transcript; see cupcake_turn_scan.hook_transcript.
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
python3 - <<'PY' 2>/dev/null || true
import os, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)

# last_text_turn, not turns[-1]: at UserPromptSubmit the new prompt may already be on disk, which
# leaves an empty trailing turn. The turn being judged is the last one that actually said something.
# Read from the end: that turn is all this needs, and the whole file is tens of MB.
turn = scan.last_text_turn_from_end(path)
if turn is None:
    sys.exit(0)

worst, count = "", 0
wordiest, words = "", 0
for run in turn.text_runs:
    paragraphs = scan.prose_paragraphs(run)
    if len(paragraphs) > count:
        worst, count = paragraphs[0], len(paragraphs)
    if not paragraphs:
        continue
    run_words = sum(len(p.split()) for p in paragraphs)
    if run_words > words:
        wordiest, words = paragraphs[0], run_words

if count > 1:
    print("WALLOFTEXT:%d:%s" % (count, " ".join(worst.split())[:60]))

# A malformed budget drops only the word line, never the paragraph line above it.
try:
    budget = int(os.environ.get("CUPCAKE_PROSE_WORD_BUDGET", "60"))
except ValueError:
    sys.exit(0)
if words > budget:
    print("PROSEWORDS:%d:%s" % (words, " ".join(wordiest.split())[:60]))
PY
