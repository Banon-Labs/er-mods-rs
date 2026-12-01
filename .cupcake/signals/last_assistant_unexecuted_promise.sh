#!/usr/bin/env bash
# Cupcake signal: last_assistant_unexecuted_promise
#
# Consumed by:
#   * no_unexecuted_promise (Stop): halts turn-end when the turn ended on a first-person promise to do
#     something, and nothing in the world is going to do it.
#
# User directive 2026-08-22: a turn must not end on "I'll <action>" with nothing running and no
# handoff to the user.
#
# The violation is four facts together:
#   1. the final prose block holds a first-person commitment to a concrete action ("I'll re-run
#      the gate", "let me check the offsets", the bare present continuous "I'm closing it");
#   2. no tool_use follows that prose;
#   3. nothing carries it: no watcher (detached shell, Monitor, SendMessage) started this turn, and
#      no live job the promise waits on ("once it lands"); an unrelated game session is not cover;
#   4. no handoff to the user (a question, a blocker, "once you've X", "next session").
# Emitted as  PROMISE:<before>:<after>:<the offending sentence>  ; empty when the turn is clean.
#
# BURIED:<before>:<after>:<sentence> is a handoff the reader never reaches: fact 4 holds, but the
# promising sentence is not the first. <before>/<after> are the characters of prose around it.
#
# Biased toward not firing: only the final prose block is scanned; the verb must be on a
# concrete-action allowlist (no stance verbs, verbs the message fulfils itself, hedges or
# negations); quoted, backticked and fenced spans are stripped. The shared classification comes
# from scripts/cupcake_turn_scan.py. Fail-open (empty output) on any error.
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
import os, re, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
events = scan.load_events(path)
turn = scan.last_text_turn(scan.split_turns(events))
if turn is None:
    sys.exit(0)

# (2) Anything after the closing prose executed it. At Stop the last block is prose by construction,
# but an interrupted turn can end on a tool call, and that turn did act.
idx = turn.last_text_index
if idx < 0 or turn.tool_after(idx):
    sys.exit(0)
final = turn.blocks[idx][1]

# Fenced, backticked and double-quoted spans are blanked (single quotes stay: I'll / I'm). Blanking
# keeps every offset, so the halt can quote the sentence from `final` as written.
def blank(m):
    return re.sub(r"[^\n]", " ", m.group(0))


scrubbed = re.sub(r"```.*?```", blank, final, flags=re.DOTALL)
scrubbed = re.sub(r"`[^`]*`", blank, scrubbed)
scrubbed = re.sub(r'"[^"]*"', blank, scrubbed)

# --- (1) first-person future commitment --------------------------------------------------------
# The openers that commit the agent ("let's" proposes joint action and is absent). The bare present
# continuous ("I'm closing it") reads as already underway, and comes last: alternation takes the
# first match, so ahead of "i'm going to" it would hand `committed_verb` the word "going".
# `committed_verb` keeps it narrow: the next non-filler word must be the -ING form of an allowlisted
# verb, so "I'm treating that as unproven" stays silent.
# A temporal adverb before a bare present verb ("Next I wire the write-back") states a plain future;
# a bare "I <verb>" without one is habitual or reporting prose and stays out. The pronoun lookahead
# keeps "Then I" from matching inside "Then I'll re-run", where it would hand `committed_verb` the
# letters "ll" and hide the "i'll" opener. Past tense ("Then I rebuilt") names no allowlisted verb.
OPENER_RE = re.compile(
    r"\b(?:i['’]?ll"
    r"|i\s+will"
    r"|i['’]?m\s+going\s+to|i\s+am\s+going\s+to"
    r"|i['’]?m\s+about\s+to|i\s+am\s+about\s+to"
    r"|let\s+me"
    r"|(?:next|then|now|first|finally|afterwards?"
    r"|after\s+(?:that|this)|from\s+(?:here|there))"
    r"\s+(?:i|we)(?!['’]|\s+(?:will|am|are|shall|would|could|should|might|may|can|had|have))"
    r"|(?:i|we)\s+then"
    r"|i['’]?m|i\s+am)\b",
    re.IGNORECASE,
)

# Words between the opener and the verb that carry no commitment either way.
FILLER = {
    "then", "now", "also", "just", "first", "next", "go", "immediately", "still", "quickly",
    "actually", "already", "instead", "finally", "again", "simply", "promptly", "right", "away",
    "ahead", "and", "straight", "also", "briefly", "properly", "fully", "quietly", "one", "more",
}

# A hedge is not a commitment, and a negation is the opposite of one. Either kills the match.
HEDGE = {
    "probably", "likely", "maybe", "perhaps", "possibly", "hopefully", "try", "attempt", "consider",
    "think", "might", "may", "plan", "intend", "want", "hope", "aim", "prefer", "need", "have",
    "should", "could", "would", "must", "can", "expect", "guess", "suppose",
}
NEGATION = {"not", "never", "no", "nothing", "avoid", "stop", "refrain", "skip", "leave", "hold"}

# Verbs naming work only a tool call can do. Not stance verbs ("keep", "treat"), verbs a message
# fulfils itself ("explain", "list"), or vague ones ("do", "handle").
ACTIONS = {
    "run", "rerun", "launch", "relaunch", "build", "rebuild", "compile", "check", "recheck",
    "reread", "recapture", "reinstall", "rerecord", "redo", "reopen",
    "verify", "validate", "test", "retest", "fix", "patch", "repair", "correct", "add", "remove",
    "delete", "drop", "write", "rewrite", "record", "save", "update", "edit", "create", "commit",
    "push", "pull", "rebase", "merge", "open", "file", "land", "implement", "apply", "revert",
    "restore", "capture", "read", "inspect", "investigate", "search", "look", "dig",
    "trace", "disassemble", "decompile", "hook", "probe", "measure", "diff", "compare", "clean",
    "stage", "package", "install", "generate", "regenerate", "wire", "refactor", "rename", "move",
    "copy", "kill", "restart", "retry", "send", "post", "reply", "document", "extend", "factor",
    "migrate", "port", "bump", "pin", "split", "tag", "publish", "deploy", "sync", "fetch",
    "download", "upload", "convert", "parse", "dump", "scan", "grep", "find", "count", "render",
    "screenshot", "audit", "lint", "format", "benchmark", "profile", "instrument", "emit",
    "register", "enable", "disable", "toggle", "configure", "tune", "adjust", "tweak", "resolve",
    "ship", "harden", "delegate", "dispatch", "spawn", "teardown", "follow",
    # Terminal actions on a branch, PR or script (`gh pr close` is a tool call).
    "close", "archive", "retire", "withdraw", "abandon",
    # In-game input is agent work in this repo (standing order: the agent drives every input), so a
    # promise to press/drive/navigate/inject is a promise of a tool call like any other.
    "press", "drive", "navigate", "inject",
}

WORD_RE = re.compile(r"[A-Za-z][A-Za-z’'\-]*")


def base_of_gerund(word):
    """The concrete-action verb an -ING form inflects, or None.

    Deliberately NOT a stemmer and deliberately NOT a second vocabulary: it proposes the three
    regular English spellings and accepts one only if it is already on ACTIONS. That is what keeps
    the tense change from widening the guard -- "reporting" proposes "report"/"reporte", neither is
    an action, so it is silent; "hoping" proposes "hop"/"hope" and is silent for the same reason,
    without needing to know that "hope" is a hedge. A free-running stemmer would instead have to be
    told, in a second list, every word it must not invent a promise out of.
    """
    if not word.endswith("ing") or len(word) < 6:
        return None
    stem = word[:-3]
    candidates = [stem, stem + "e"]
    if len(stem) > 2 and stem[-1] == stem[-2]:
        candidates.append(stem[:-1])  # commit -> committing, run -> running
    for cand in candidates:
        if cand in ACTIONS:
            return cand
    return None


def committed_verb(tail):
    """The concrete-action verb this opener commits to, or None."""
    for raw in WORD_RE.findall(tail)[:6]:
        word = raw.lower().replace("’", "'").strip("-'")
        if word in FILLER:
            continue
        if word in NEGATION or word in HEDGE:
            return None
        if word in ACTIONS:
            return word
        # A hyphenated re- form is the same verb; a merged one is enumerated in ACTIONS, since
        # stripping "re" turns "report" into "port".
        if word.startswith("re-") and word[3:] in ACTIONS:
            return word
        # Present continuous: "I'm closing it", "I'm reverting it", "I'm landing it". Same verb, same
        # allowlist, one tense later -- and the same hyphenated-re- rule ("re-recording").
        base = base_of_gerund(word)
        if base:
            return base
        if word.startswith("re-") and base_of_gerund(word[3:]):
            return word
        return None
    return None


def sentence_span(text, at):
    """Start and end of the sentence holding offset `at`, found in the scrubbed text.

    The start matters as much as the end. A promise is often the second half of an ask --
    "Reply `authorize <sha>` and I'll push" -- and quoting from the opener alone hands the agent
    "I'll push", which hides the half that made it a handoff.
    """
    start = 0
    for m in re.finditer(r"[.!?\n]", text[:at]):
        start = m.end()
    while start < at and text[start].isspace():
        start += 1
    end = len(text)
    for m in re.finditer(r"[.!?\n]", text[at:]):
        end = at + m.start() + 1
        break
    return start, end


def clause(start, end):
    """The offending sentence as written, collapsed and clipped, for quoting back at the agent."""
    return " ".join(final[start:end].split())[:160]


# The last committing sentence, the one nearest where the turn stopped, is what the halt quotes.
# "let me" opens a promise only when the agent says it: "the guard won't let me retry it" reports a
# refusal.
REFUSED_LET_RE = re.compile(
    r"(?:\b(?:not|never|won['’]?t|wouldn['’]?t|doesn['’]?t|didn['’]?t|can['’]?t|cannot|couldn['’]?t"
    r"|refuses?\s+to|refused\s+to)\s+)$",
    re.IGNORECASE,
)

promise = None
for m in OPENER_RE.finditer(scrubbed):
    if m.group(0).lower().startswith("let") and REFUSED_LET_RE.search(scrubbed[max(0, m.start() - 30):m.start()]):
        continue
    if committed_verb(scrubbed[m.end():m.end() + 120]):
        span = sentence_span(scrubbed, m.start())
        promise = clause(*span)
if not promise:
    sys.exit(0)

# Prose characters around the promising sentence, counted on the written message, backticks included.
before = len(final[:span[0]].strip())
after = len(final[span[1]:].strip())

# --- (4) the obligation was handed to the user -------------------------------------------------
# Over the whole closing message: a question, a blocker, a dependency on the user, or "this needs
# re-initiating".
HANDOFF_RE = re.compile(
    r"\?"
    r"|\bonce\s+(?:you|your|the\s+user)\b"
    r"|\bwhen\s+(?:you|your|the\s+user)\b"
    r"|\bafter\s+(?:you|your|the\s+user)\b"
    r"|\bif\s+(?:you|your|the\s+user)\b"
    r"|\bas\s+soon\s+as\s+you\b"
    r"|\b(?:while|until)\s+you\b"
    r"|\bunless\s+you\b"
    r"|\byou'?(?:ll|d)\s+(?:need|have)\s+to\b|\byou\s+will\s+need\s+to\b"
    r"|\byou\s+(?:need|have)\s+to\b"
    r"|\bneed\s+you\s+to\b|\bneed\s+the\s+user\s+to\b"
    r"|\blet\s+me\s+know\b|\btell\s+me\b|\bping\s+me\b|\bcome\s+back\s+to\s+me\b"
    # An imperative reply request -- "Reply `authorize <sha>` and I'll push" -- is the plainest
    # hand-off there is, and the regex missed it until 2026-10-19. Sentence-initial only, so the
    # agent narrating its own "reply" (a SendMessage, a PR comment) is not read as an ask.
    r"|(?:^|[.!?\n]\s*)reply\b"
    r"|\byour\s+call\b|\bsay\s+the\s+word\b|\bup\s+to\s+you\b"
    r"|\bre-?initiate\b|\bre-?ask\b|\bask\s+me\s+again\b|\bask\s+again\b"
    r"|\bnext\s+(?:session|turn|time)\b|\bfollow-?up\s+turn\b"
    r"|\bblocked\s+on\b|\bcan'?t\s+proceed\b|\bcannot\s+proceed\b"
    r"|\brequires?\s+(?:you|your|a\s+user|the\s+user)\b"
    r"|\bneeds?\s+(?:you|your)\b",
    re.IGNORECASE,
)
#
# A handoff exempts the promise only when the promising sentence opens the message; otherwise the
# verdict is `BURIED`, so the ask moves to the front. Only an ask can be buried ("next time I'll wire
# it" is a lesson), so the sentence must address the user: a reply request, a question, or a "you".
USER_ASK_RE = re.compile(r"(?:^|[.!?\n]\s*)reply\b|\?|\byou(?:r|['’]\w+)?\b", re.IGNORECASE)
if HANDOFF_RE.search(scrubbed) or scan.blocked_on_user(scrubbed):
    if before == 0 or not USER_ASK_RE.search(scrubbed[span[0]:span[1]]):
        sys.exit(0)
    sys.stdout.write(f"BURIED:{before}:{after}:{promise}")
    sys.exit(0)

# --- (3) something is already carrying it ------------------------------------------------------
# A live job covers a promise only when this turn started it (its exit wakes the agent) or the
# promise waits on its result; an unrelated game session the user is inspecting does not.
WAITS_ON_RESULT_RE = re.compile(
    r"\b(?:when|once|after|as\s+soon\s+as|the\s+moment|while|until)\b[^.\n]{0,60}?"
    r"\b(?:it|that|they|its|their|the\s+\w+)\b"
    r"|\b(?:its|their)\s+(?:output|log|logs|result|results|findings?|verdict)\b"
    r"|\bwhatever\s+(?:it|they)\s+\w+"
    r"|\bif\s+(?:it|that|they)\s+\w+",
    re.IGNORECASE,
)
live = scan.live_background_work(events)
if live and (live.watcher or WAITS_ON_RESULT_RE.search(scrubbed)):
    sys.exit(0)

sys.stdout.write(f"PROMISE:{before}:{after}:{promise}")
PY
