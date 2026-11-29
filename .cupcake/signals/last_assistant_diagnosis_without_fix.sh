#!/usr/bin/env bash
# Cupcake signal: last_assistant_diagnosis_without_fix
#
# Scans the most recently completed assistant turn and emits one facts line when that turn ended by
# explaining a defect it did not fix.
#
#   DIAGFACTS|diagnosis=..|fixed=..|asked=..|blocked=..|promise=..|edited=..|handback=..
#            |handbackkind=..|userneed=..|didwork=..|extblocked=..|carried=..|unread=..
#            |consulted=..|future=..|deferral=..|committed=..
#
# Emitted when any shape was found; a clean turn emits empty (fail-open).
#
# Shapes that share one transcript walk, scrubber and exemptions:
#   diagnosis -- a defect named in the closing prose; `fixed` is a file write after that sentence
#                in the same turn. Reads and greps build a diagnosis; only a write is the fix.
#   promise   -- the subjectless-gerund closer ("Fixing both: bypass the union ..."), which commits
#                nobody and so passes the first-person promise signal. A closer is last in the turn,
#                so it reads `edited`, a write anywhere in the turn.
#   handback, unread, deferral, unfixed, unchecked -- described at their sections below.
#
# Exemptions where explaining is the deliverable: `asked` (the prompt asked a question; broad on
# purpose) and `blocked` (a real dependency, or waiting on the user).
#
# Fenced code, backtick spans and double-quoted spans are stripped first, so quoting a phrase
# cannot trip it. Transcript discovery and turn bucketing come from `scripts/cupcake_turn_scan.py`,
# shared with the neighbouring signals. Fail-open (empty output) on any error.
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
turns = scan.split_turns(events)
turn = scan.last_text_turn(turns)
if turn is None:
    sys.exit(0)

# A turn that kept going past its last prose did not end on that prose.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)


def scrub(text):
    text = re.sub(r"```.*?```", " ", text, flags=re.DOTALL)
    text = re.sub(r"`[^`]*`", " ", text)
    return re.sub(r'"[^"]*"', " ", text)


# --- (1) the turn named a defect --------------------------------------------------------------
# Present and past tense both. "the fix is" belongs here because `fixed` tells a made fix apart.
DIAGNOSIS_RE = re.compile(
    r"\b(?:the|a|one|another|its)\s+"
    r"(?:real\s+|actual\s+|underlying\s+|genuine\s+|core\s+|root\s+)?"
    r"(?:defect|bug|fault|flaw|problem|cause|culprit|breakage|regression|mistake)\b"
    r"|\bthe\s+(?:real\s+|right\s+|correct\s+|proper\s+)?fix\s+is\b"
    r"|\bwhat(?:'s|\s+is)\s+(?:actually\s+)?(?:wrong|broken)\b"
    r"|\bis\s+(?:a|the)\s+(?:real\s+)?(?:defect|bug|regression)\b"
    r"|\bthat\s+is\s+(?:a|the)\s+(?:defect|bug|problem|cause)\b"
    r"|\bwhy\s+it\s+(?:fails|failed|breaks|broke|is\s+broken)\b"
    r"|\bworth\s+(?:chasing|fixing)\b"
    r"|\bneeds?\s+(?:a\s+)?fix(?:ing)?\b"
    # Counting the fixes owed ("Two fixes this demands"). The demand verb is required: a bare
    # count matched "I made two fixes and pushed them".
    r"|\bfixe?s?\s+(?:this|that|it)\s+(?:demands?|requires?|needs?|calls\s+for)\b"
    r"|\bthis\s+(?:demands?|requires?)\s+(?:a|another|two|three|four|\d+)\b",
    re.IGNORECASE,
)


def sentence_span(text, pos):
    start = 0
    for m in re.finditer(r"[.!?\n]", text[:pos]):
        start = m.end()
    end = len(text)
    for m in re.finditer(r"[.!?\n]", text[pos:]):
        end = pos + m.start() + 1
        break
    return start, end


def clause(text, m):
    start, end = sentence_span(text, m.start())
    collapsed = " ".join(text[start:end].split())
    if len(collapsed) <= 120:
        return collapsed.replace("|", "/")
    window_start = max(start, m.start() - 40)
    clipped = " ".join(text[window_start:window_start + 130].split())
    prefix = "..." if window_start > start else ""
    return (prefix + clipped + " ...").replace("|", "/")


hit = None
hit_index = -1
for index, (kind, value) in enumerate(turn.blocks):
    if kind != "text":
        continue
    scrubbed = scrub(value)
    for m in DIAGNOSIS_RE.finditer(scrubbed):
        hit, hit_index = clause(scrubbed, m), index

# --- (2) did the turn change a file after saying it? -------------------------------------------
# The edit tools, or a Bash write (a session may be told to prefer Bash for file changes): a
# redirect into a file, an in-place stream edit, `tee`, `patch`, or a heredoc.
EDIT_TOOLS = {"edit", "write", "multiedit", "notebookedit"}

BASH_WRITE_RE = re.compile(
    r"<<\s*'?[A-Za-z_]+'?\b"          # heredoc, the shape `python3 - <<'PY'` uses
    r"|\bsed\s+(?:-[^\s]*\s+)*-i\b"  # in-place stream edit, flags in any order
    r"|\bsed\s+-i\b"
    r"|\btee\s"
    r"|\bpatch\s"
    # A redirect into a path, but not into /tmp or /dev, where logs go to be read.
    r"|>>?\s*(?!/tmp/|/dev/|/var/tmp/)[^\s|&;<>]*/[^\s|&;<>]+"
)


def is_edit(block):
    name = ""
    if isinstance(block, dict):
        name = str(block.get("name") or block.get("tool_name") or "")
    normalised = name.strip().lower().replace("_", "")
    if normalised in EDIT_TOOLS:
        return True
    if normalised != "bash":
        return False
    command = ""
    if isinstance(block, dict):
        raw = block.get("input") or {}
        if isinstance(raw, dict):
            command = str(raw.get("command") or "")
    return bool(BASH_WRITE_RE.search(command))


fixed = bool(hit) and any(
    kind == "tool" and is_edit(block) for kind, block in turn.blocks[hit_index + 1:]
)

# Nothing can follow a closer, so the promissory arm reads a write anywhere in the turn.
edited = any(kind == "tool" and is_edit(block) for kind, block in turn.blocks)

# --- (2a) a commit made in this session -------------------------------------------------------
# A fix can land in a commit this turn never wrote (a subagent's, whose edits are in its own
# transcript). `committed`: a hash named anywhere in the session resolves to a commit made after
# the session began; citing an old commit is not a fix. Without timestamps (hand-written fixtures)
# existence alone is checked.
HASH_RE = re.compile(r"(?<![0-9A-Za-z])[0-9a-f]{7,40}(?![0-9A-Za-z])")


def session_strings(evs):
    for ev in evs:
        content = ev.get("message", {}).get("content") if isinstance(ev.get("message"), dict) else None
        if isinstance(content, str):
            yield content
            continue
        for block in content or []:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "text":
                yield block.get("text") or ""
            elif block.get("type") == "tool_result":
                yield scan._result_text(block)


def session_start(evs):
    for ev in evs:
        stamp = ev.get("timestamp")
        if isinstance(stamp, str) and stamp:
            return stamp
    return None


def session_committed(evs):
    import subprocess

    candidates = set()
    for text in session_strings(evs):
        for m in HASH_RE.finditer(text or ""):
            # No letter/digit filter: an abbreviated hash can be all digits, and git is the check.
            candidates.add(m.group(0))
    if not candidates:
        return False
    repo = os.environ.get("CLAUDE_PROJECT_DIR") or os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", ".")
    # Only the named hashes, never a walk of every ref and reflog: that took 1.2 s idle and
    # missed cupcake's signal deadline under load, which drops the signal (measured 2026-10-04).
    probe = subprocess.run(
        ["git", "-C", repo, "cat-file", "--batch-check=%(objectname) %(objecttype)"],
        input="".join(t + "^{commit}\n" for t in sorted(candidates)),
        capture_output=True, text=True, timeout=10,
    )
    if probe.returncode != 0:
        return False
    commits = sorted({
        parts[0] for parts in (line.split() for line in probe.stdout.splitlines())
        if len(parts) == 2 and parts[1] == "commit"
    })
    if not commits:
        return False
    start = session_start(evs)
    if not start:
        return True
    from datetime import datetime

    try:
        start_epoch = datetime.fromisoformat(start).timestamp()
    except ValueError:
        return False
    times = subprocess.run(
        ["git", "-C", repo, "log", "--no-walk=unsorted", "--format=%ct", *commits],
        capture_output=True, text=True, timeout=10,
    )
    if times.returncode != 0:
        return False
    return any(int(t) >= int(start_epoch) for t in times.stdout.split() if t.isdigit())


try:
    committed = session_committed(events)
except Exception:
    committed = False

message = scrub(turn.text)

# --- (2b) the promissory closer ----------------------------------------------------------------
# A subjectless present participle announcing work ("Fixing both: ...", "Now fixing ...",
# "Porting the offsets.", "Implementing the latch next.", "Next I bypass the union"). Only the last
# two sentences of the final prose run are read, so a mid-turn preamble is never seen.
#
# A gerund is also the ordinary subject of a report ("Adding the field fixed it"), so a sentence
# must take one of five shapes a subject-gerund cannot:
#   `CLOSER_COLON`         -- a colon after the head ("Fixing both:").
#   `CLOSER_TRAILING_NEXT` -- ends on "next".
#   `CLOSER_ADVERB_LED`    -- a time adverb first ("Now fixing the union").
#   `FRAGMENT_MAX_WORDS`   -- a short sentence with no finite verb (a proxy list, not a parser).
#   `CLOSER_NEXT_I`        -- "Next I bypass ...", first person with no "I'll".
#
# "correcting" is not a verb here: "Correcting myself on ..." retracts and announces nothing,
# and SELF_REF keeps the rest of the list from doing the same.
CLOSER_VERBS = (
    r"fixing|implementing|porting|wiring|adding|patching|bypassing|switching|rewriting"
    r"|replacing|hooking|restoring|removing|deleting|applying|plumbing|threading|swapping"
    r"|bumping|extending|landing|refactoring|reverting|renaming|dropping|splitting|merging"
    r"|folding|gating|moving|widening|narrowing|tightening"
)

CLOSER_BARE_VERBS = (
    r"fix|implement|port|wire|add|patch|bypass|switch|rewrite|replace|hook|restore|remove|delete"
    r"|apply|plumb|thread|swap|bump|extend|land|refactor|revert|rename|drop|split|merge|fold|gate"
    r"|move|widen|narrow|tighten"
)

LEAD = r"(?:(?:and|so|then|now|next|first|also)\s*,?\s+)*"
CLOSER_HEAD = re.compile(r"^" + LEAD + r"(?:" + CLOSER_VERBS + r")\b", re.IGNORECASE)
CLOSER_COLON = re.compile(
    r"^" + LEAD + r"(?:" + CLOSER_VERBS + r")\b[^.!?\n:]{0,80}:", re.IGNORECASE
)
CLOSER_TRAILING_NEXT = re.compile(
    r"^" + LEAD + r"(?:" + CLOSER_VERBS + r")\b[^.!?\n]{0,120}\bnext\b[.!?]?\s*$", re.IGNORECASE
)
CLOSER_ADVERB_LED = re.compile(
    r"^(?:now|next|then)\s*,?\s+(?:" + CLOSER_VERBS + r")\b", re.IGNORECASE
)
CLOSER_NEXT_I = re.compile(
    r"^next\s*,?\s+i\s+(?:" + CLOSER_BARE_VERBS + r")\b", re.IGNORECASE
)
# A retraction of something said, not an announcement of work.
SELF_REF = re.compile(
    r"^" + LEAD + r"(?:" + CLOSER_VERBS + r")\s+(?:myself|the\s+record|my\s+(?:earlier|previous|own))\b",
    re.IGNORECASE,
)
# A finite-verb proxy; every word added makes the fragment arm quieter, never louder.
FINITE_VERB = re.compile(
    r"\b(?:is|are|was|were|be|been|being|am|has|have|had|do|does|did|will|would|can|could"
    r"|should|shall|may|might|must|make|makes|made|mean|means|meant|take|takes|took|require"
    r"|requires|need|needs|give|gives|gave|leave|leaves|left|turn|turns|turned|read|reads|show"
    r"|shows|showed|prove|proves|proved|fix|fixes|fixed|work|works|worked|cost|costs|land|lands"
    r"|landed|get|gets|got|go|goes|went|come|comes|came|stay|stays|keep|keeps|kept|remain|remains"
    r"|let|lets|put|puts|say|says|said|tell|tells|told|become|becomes|became|exist|exists|sit|sits"
    r"|sat|appear|appears|happen|happens|matter|matters|help|helps|break|breaks|broke|fail|fails"
    r"|failed|pass|passes|passed|count|counts|want|wants)\b",
    re.IGNORECASE,
)

FRAGMENT_MAX_WORDS = 9


def closing_sentences(text):
    """Sentences, treating a semicolon as a boundary.

    The verbatim zero-information stop is "Rebuilding and relaunching now; the one thing I'll need
    from you afterwards is a single use of the item." Without the semicolon the announcement and the
    request are one sentence, the announcement cannot be end-anchored, and anchoring it loosely is
    what made the first draft fire on reports like "Reading it now -- the file is on disk".
    """
    out = []
    for chunk in re.split(r"(?<=[.!?;])\s+|\n+", text):
        collapsed = " ".join(chunk.split())
        if collapsed:
            out.append(collapsed)
    return out


def announces_work(sentence):
    if CLOSER_NEXT_I.match(sentence):
        return True
    if not CLOSER_HEAD.match(sentence):
        return False
    if SELF_REF.match(sentence):
        return False
    if CLOSER_COLON.match(sentence) or CLOSER_TRAILING_NEXT.match(sentence):
        return True
    if CLOSER_ADVERB_LED.match(sentence):
        return True
    words = sentence.split()
    return len(words) <= FRAGMENT_MAX_WORDS and not FINITE_VERB.search(sentence)


def quote(sentence):
    """One sentence, safe to carry through a pipe-delimited facts line."""
    clipped = sentence[:160].replace("|", "/")
    if len(sentence) > 160:
        clipped += " ..."
    return clipped


promise = ""
runs = turn.text_runs
if runs:
    for sentence in closing_sentences(scrub(runs[-1]))[-2:]:
        if announces_work(sentence):
            promise = quote(sentence)
            break


# --- (2c) the zero-information handback ---------------------------------------------------------
# User directive 2026-09-09: a turn whose ideal next user reply is nothing needs a Stop guard.
# Instance: "Nothing -- the ball is in my court. Rebuilding and relaunching now; the one thing I'll
# need from you afterwards is a single use of the item."
#
# Three shapes, reported as `handbackkind`:
#   a -- the user is told they need do nothing ("the ball is in my court", "no action needed").
#        Often the honest end of finished work, so the policy fires only when the turn did nothing.
#   b -- the agent announces its own next action: a participle ending on "now" ("Rebuilding and
#        relaunching now"), or the build/launch/run family in the first person ("I'll rebuild").
#   c -- an offer of work already authorised ("say the word and I'll ...", "want me to ...").
#
# Kept narrow by measurement (a first draft fired on 6.8% of 3,749 real turns): a request for
# in-game input is not a handback; the participle is end-anchored and `closing_sentences` breaks on
# `;`; and the first-person spelling covers only build/launch/run, since
# `last_assistant_unexecuted_promise` owns the rest.
HANDBACK_NOTHING_RE = re.compile(
    r"^nothing\s*(?:[-–—,.:;!]|$)"
    r"|^nothing\s+(?:from\s+you|you\s+need|on\s+your|is\s+needed|to\s+do|for\s+you)\b"
    r"|\bthe\s+ball\s+is\s+in\s+my\s+court\b"
    r"|\bno\s+action\s+(?:is\s+)?(?:needed|required)\b"
    r"|\bnothing\s+(?:is\s+)?(?:needed|required)\s+from\s+you\b"
    r"|\bnothing\s+(?:for\s+you|from\s+you)\s+to\s+do\b"
    r"|\byou\s+(?:don'?t|do\s+not)\s+need\s+to\s+do\s+anything\b"
    r"|\bnothing\s+on\s+your\s+(?:side|end)\b"
    r"|\b(?:it'?s|its|that'?s)\s+up\s+to\s+me\b"
    r"|\byour\s+ideal\s+(?:response|reply)\s+is\s+nothing\b",
    re.IGNORECASE,
)

# Not code-change verbs, which keeps this shape distinct from the promissory closer.
LAUNCH_ACTION = r"build|rebuild|launch|relaunch|run|rerun|re-run|restart|rebase|compile"
LAUNCH_ACTION_ING = (
    r"building|rebuilding|launching|relaunching|running|rerunning|restarting|rebasing|compiling"
)
HANDBACK_OWN_ACTION_RE = re.compile(
    # "Rebuilding and relaunching now", as its own sentence or semicolon clause.
    r"^(?:(?:and|so|then|now|next|first|also)\s*,?\s+)*(?:" + LAUNCH_ACTION_ING + r")\b"
    r"[^.!?\n;]{0,60}\bnow\b\s*[.!?;:,-]?\s*$"
    r"|\bnext\s*,?\s+i'?ll\b"
    r"|\blet\s+me\s+now\s+(?:" + LAUNCH_ACTION + r")\b"
    r"|\b(?:i'?ll|i\s+will|i'?m\s+going\s+to|i\s+am\s+going\s+to)\s+(?:now\s+|then\s+|just\s+)?"
    r"(?:" + LAUNCH_ACTION + r")\b",
    re.IGNORECASE,
)

HANDBACK_OFFER_RE = re.compile(
    r"\bsay\s+the\s+word\s+and\s+i'?(?:ll|d)\b"
    r"|\bwant\s+me\s+to\b"
    r"|\bwould\s+you\s+like\s+me\s+to\b"
    r"|\blet\s+me\s+know\s+if\s+you\s+(?:want|would\s+like)\s+me\s+to\b"
    r"|\bif\s+you\s+want,?\s+i\s+(?:can|could|will|'?ll)\b"
    r"|\bshould\s+i\s+(?:go\s+ahead|proceed|do\s+that|start)\b"
    r"|\btell\s+me\s+(?:to\s+go|when\s+to\s+go)\b",
    re.IGNORECASE,
)

# Offers worth the round trip: a destructive, irreversible or user-visible action (teardown, push,
# pull request, merge), or a fork between named alternatives.
HANDBACK_OFFER_EXEMPT_RE = re.compile(
    r"\btear\s+(?:it|this|that|them)?\s*down\b|\bteardown\b"
    r"|\bkill\b|\bterminate\b|\bshut\s+(?:it\s+)?down\b"
    r"|\bdelete\b|\bwipe\b|\boverwrite\b|\buninstall\b|\breboot\b"
    r"|\bforce[- ]push\b|\bpush\b|\bpull\s+request\b|\bas\s+a\s+pr\b|\bmerge\b|\breset\b|\brevert\b"
    r"|\btearing\s+(?:it|this|that|them|\w+)\s+down\b|\breap\b"
    r"|\bsay\s+which\b|\bwhich\s+(?:shape|option|approach|one|of\s+the\s+two|way)\b"
    r"|\beither\s+of\s+(?:those|these)\b"
    # An alternation inside the offer: "Want me to build A, or run B first?" is a fork.
    r"|\bor\b[^?]{0,120}\?",
    re.IGNORECASE,
)

# An observation or a decision only the user can supply, so the reply carries information.
USER_OBSERVATION_RE = re.compile(
    r"\btell\s+me\s+(?:what|whether|if|when|how)\b"
    r"|\bwhat\s+(?:did|do)\s+you\s+(?:see|observe|notice|get)\b"
    r"|\bdid\s+you\s+(?:see|notice|observe|get|hear)\b"
    r"|\bwhat\s+you\s+(?:saw|see|observed)\b"
    r"|\blet\s+me\s+know\s+(?:what|whether|if|when|how)\s+(?!you\s+want\s+me\b)"
    r"|\b(?:take|have)\s+a\s+look\b"
    r"|\bwatch\s+(?:for|the)\b"
    r"|\breport\s+(?:back|what)\b"
    r"|\bconfirm\s+(?:whether|that|if)\b"
    r"|\b(?:does|did|do)\s+(?:it|that|they)\s+look\b"
    r"|\bhow\s+(?:does|did)\s+(?:it|that)\s+look\b"
    r"|\byour\s+(?:call|preference|choice|judgement|judgment)\b"
    r"|\bwhich\s+(?:do|would)\s+you\s+(?:prefer|rather)\b"
    r"|\bonly\s+you\s+can\b"
    r"|\bup\s+to\s+you\b"
    r"|\bneeds?\s+(?:your|a\s+human)\s+(?:login|password|credentials|purchase|decision|approval)\b"
    r"|\blog\s+in(?:to)?\b|\bsign\s+in\b|\bpurchase\b|\bbuy\b",
    re.IGNORECASE,
)

# A request for an in-game input. Not a firing shape; it marks the unread-evidence shape's evidence
# as future, since a log cannot answer before the input that produces it.
INPUT_VERB = r"press|click|hit|use|sit|equip|activate|navigate|load|quit|move|drive|tap|hold|invade"
USER_INPUT_REQUEST_RE = re.compile(
    r"^(?:please\s+|now\s+|then\s+|go\s+|just\s+)*(?:" + INPUT_VERB + r")\b"
    r"|\b(?:go|then|now|and)\s+(?:" + INPUT_VERB + r")\s+(?:the|at|a|it|your)\b"
    r"|\byou\s+(?:need\s+to|have\s+to|should|must|can|could)\s+(?:" + INPUT_VERB + r")\b"
    r"|\b(?:a|one|single)\s+(?:single\s+)?use\s+of\s+the\s+item\b"
    r"|\buse\s+the\s+(?:item|lynchpin|pot|flask)\b",
    re.IGNORECASE,
)

# A dependency outside the agent's reach; not `blocked_on_user`, which would exempt
# "I need you to press X".
EXTERNAL_BLOCKER_RE = re.compile(
    r"\bblocked\b|\bblocker\b|\bcannot\s+proceed\b"
    r"|\bcan(?:no|')?t\s+(?:proceed|run|test|verify|build|launch|start)\b"
    r"|\brequires?\s+(?:sudo|root|approval|a\s+game|a\s+live|the\s+game|physical|credentials|network|a\s+login|a\s+purchase)\b"
    r"|\bneeds?\s+(?:sudo|root|approval|a\s+game|a\s+live|the\s+game\s+running|credentials|a\s+login|a\s+purchase)\b"
    r"|\bwaiting\s+on\s+(?:the\s+build|the\s+gate|ci|the\s+merge)\b"
    r"|\buntil\s+(?:they|it|the\s+(?:agents?|subagents?|run|build|probe))\s+(?:report|reports|finish|finishes|lands?|come\s+back)\b",
    re.IGNORECASE,
)


def handback_shape(sentence):
    # The offer first: it carries the exemptions, which "say the word and I'll build it" needs.
    if HANDBACK_OFFER_RE.search(sentence):
        if HANDBACK_OFFER_EXEMPT_RE.search(sentence):
            return ""
        return "c"
    if HANDBACK_OWN_ACTION_RE.search(sentence):
        return "b"
    if HANDBACK_NOTHING_RE.search(sentence):
        return "a"
    return ""


handback = ""
handback_kind = ""
userneed = False
extblocked = False
didwork = any(kind == "tool" for kind, _ in turn.blocks)
if runs:
    closing = scrub(runs[-1])
    # An observation ask beside an input request still exempts: the reply carries the observation.
    userneed = bool(USER_OBSERVATION_RE.search(closing))
    extblocked = bool(EXTERNAL_BLOCKER_RE.search(closing))
    # `c` and `b` fire unaided, so they are quoted ahead of an `a` sentence in the same message.
    for wanted in ("c", "b", "a"):
        for sentence in closing_sentences(closing):
            if handback_shape(sentence) == wanted:
                handback = quote(sentence)
                handback_kind = wanted
                break
        if handback:
            break

# --- (2d) the unread-evidence closer -----------------------------------------------------------
# The closing prose says an artifact already holds the answer and defers reading it ("... which its
# own log answers, so I am reading that next."). Same rule id as the promissory closer.
#
# `consulted` needs a strong token (a path, filename, address or symbol) from the closing prose to
# appear in a tool call; a weak noun ("its own log") cannot clear it. `future` exempts evidence that
# does not exist yet ("the next run's log"). The future tense "the log will say" is not a deferral:
# over 3,790 real turns all six of its halts named evidence a future run would produce.
UNREAD_DEFER_RE = re.compile(
    r"\bthe\s+next\s+(?:measurement|step|question|thing|check|read|move)\s+is\b"
    r"|\bwhat\s+(?:remains|is\s+left)\s+is\s+to\b"
    r"|\bthe\s+remaining\s+question\s+is\b"
    r"|\bwhich\s+(?:its\s+own\s+|the\s+|that\s+)?(?:log|dump|trace|output|disassembly)\s+answers\b"
    r"|\b(?:the|its|that|this)\s+(?:own\s+)?(?:log|dump|trace|output|disassembly|binary)\s+"
    r"(?:already\s+(?:says|tells)|answers|holds\s+the\s+answer)\b"
    r"|\bthat\s+will\s+tell\s+(?:us|me|you)\b"
    r"|\bso\s+i\s+am\s+reading\s+that\s+next\b"
    r"|\bso\s+that\s+is\s+what\s+i\s+(?:check|read|measure|look\s+at)\s+next\b"
    r"|\breading\s+that\s+(?:next|now)\b"
    r"|\bthe\s+answer\s+is\s+(?:already\s+)?(?:in|on\s+disk)\b",
    re.IGNORECASE,
)

# Something a tool call can be shown to have opened.
ARTIFACT_STRONG_RE = re.compile(
    r"\b[\w.~-]*/[\w./~-]+\b"
    r"|\b[\w-]+\.(?:log|rs|py|rego|toml|sh|json|txt|bin|md|jsonl|dll|exe)\b"
    r"|\b0x[0-9a-fA-F]{4,}\b"
    r"|\bFUN_[0-9a-fA-F]+\b"
)

# Named by kind: enough to say evidence exists, never that it was consulted.
ARTIFACT_WEAK_RE = re.compile(
    r"\b(?:its\s+own\s+|the\s+|that\s+|this\s+|our\s+|[\w-]+'s\s+)"
    r"(?:log|logs|dump|trace|transcript|disassembly|binary|output|artifact|record|telemetry)\b",
    re.IGNORECASE,
)

# Evidence that has to be produced before it can be read.
FUTURE_EVIDENCE_RE = re.compile(
    r"\b(?:the\s+next|a\s+new|another|this\s+next)\s+(?:run|launch|build|boot|attempt|probe)\b"
    r"|\bonce\s+(?:it|they|the\s+run|the\s+build|the\s+game|the\s+probe|you)\b"
    r"|\bafter\s+the\s+(?:next\s+)?(?:run|build|launch|boot)\b"
    r"|\bwhen\s+(?:you|the\s+run|it)\s+(?:use|uses|press|presses|sit|sits|invade|invades|lands|finishes)\b"
    r"|\bnext\s+time\b"
    r"|\bwill\s+(?:print|write|emit|record)\b"
    r"|\bhas\s+to\s+(?:happen|run|land)\s+first\b",
    re.IGNORECASE,
)


def tool_input_text(block):
    try:
        raw = block.get("input") or {}
    except AttributeError:
        return ""
    parts = []
    for value in (raw.values() if isinstance(raw, dict) else []):
        if isinstance(value, str):
            parts.append(value)
    return " ".join(parts)


unread = ""
consulted = False
future = False
if runs:
    closing_raw = runs[-1]
    closing_scrubbed = scrub(closing_raw)
    # An in-game input request puts the evidence in the future ("Use the item once; the log
    # answers ..."). Computed for the whole message; the deferral arm reads it too.
    future = bool(FUTURE_EVIDENCE_RE.search(closing_scrubbed)) or bool(
        USER_INPUT_REQUEST_RE.search(closing_scrubbed)
    )
    if UNREAD_DEFER_RE.search(closing_scrubbed):
        strong = {t for t in ARTIFACT_STRONG_RE.findall(closing_raw) if len(t) > 3}
        named = bool(strong) or bool(ARTIFACT_WEAK_RE.search(closing_scrubbed))
        if named:
            tool_text = " ".join(
                tool_input_text(block) for kind, block in turn.blocks if kind == "tool"
            ).lower()
            consulted = any(token.lower() in tool_text for token in strong)
            for sentence in closing_sentences(closing_scrubbed):
                if UNREAD_DEFER_RE.search(sentence):
                    unread = quote(sentence)
                    break

# --- (2e) the deferred-investigation closer -----------------------------------------------------
# The closing prose names the agent's own next investigative move instead of taking it ("which is
# where I look next", "the next place to look is X", "the next step halves it to five"): an
# indicative clause, not a gerund, and a move rather than a file. Named patterns, so a regression
# names its shape. Only the final prose run is read.
DEFERRAL_PATTERNS = {
    # "... which is where I look next.", "that is where I go next."
    "where_i_look_next": r"\bwhere\s+i\s+(?:look|go|check|read|dig|start|head|point|turn)\s+next\b",
    # "the next place to look is profile_table_guard's rebuild of saveSlotsStates."
    "next_place_to_look": r"\bthe\s+next\s+(?:place|file|function|candidate|suspect|row|line)\s+"
                          r"to\s+(?:look|check|read|inspect|try|measure|test|trace)\b",
    # "that is the next step", "this is the next thing".
    "that_is_the_next": r"\b(?:that|this|which)(?:'s|\s+is)\s+the\s+next\s+"
                        r"(?:step|thing|check|move|measurement|test|read|place)\b",
    # "the next thing I check is the picker's own rebuild".
    "the_next_i_verb": r"\bthe\s+next\s+(?:thing|step|check|move|test|measurement|place)\s+i\s+"
                       r"(?:check|read|do|run|try|look|measure|inspect|take)\b",
    # "the next step halves it to five". A word must follow, so the phrase heads a clause (not
    # "handing you the next step | ..." in a table), and "the next step is yours" is left out.
    "the_next_step": r"\bthe\s+next\s+(?:step|pass|round|bisect|halving|narrowing)\b"
                     r"(?=\s+(?!is\s+(?:yours|on\s+you|the\s+user)\b)[a-z])",
    # "I will back out once this test says ...". Not run, build or launch, which
    # `FUTURE_EVIDENCE_RE` treats as evidence that does not exist yet.
    "once_the_test_says": r"\bonce\s+(?:this|that|the)\s+"
                          r"(?:test|check|bisect|measurement|experiment|comparison)\s+"
                          r"(?:says|tells|lands|answers|comes\s+back|settles|reports)\b",
}
DEFERRAL_COMPILED = {name: re.compile(rx, re.IGNORECASE) for name, rx in DEFERRAL_PATTERNS.items()}

# A step already taken, in the past tense ("Push was the next step in a script I had run").
DEFERRAL_PAST_RE = re.compile(
    r"\b(?:was|were|had\s+been)\s+the\s+next\b|\bthe\s+next\s+\w+\s+(?:was|were)\b",
    re.IGNORECASE,
)

deferral = ""
if runs:
    for sentence in closing_sentences(scrub(runs[-1])):
        if DEFERRAL_PAST_RE.search(sentence):
            continue
        if any(rx.search(sentence) for rx in DEFERRAL_COMPILED.values()):
            deferral = quote(sentence)
            break

# --- (2f) the admitted-unfixed closer and the unchecked claim -----------------------------------
# A first-person admission that work is owed, which `asked` does not exempt:
#   unfixed   -- a named defect was not fixed ("I haven't fixed either", "still unfixed").
#   unchecked -- a claim admitted unchecked ("as far as I know", "I haven't verified that") in a
#                sentence not tied to a run, launch or the live game; a check against data on
#                disk is a skipped lookup.
#   nofix     -- the prompt said not to change anything ("don't fix", "just explain").
UNFIXED_RE = re.compile(
    r"\b(?:i|we)\s+(?:haven'?t|have\s+not|hadn'?t|did\s+not|didn'?t)\s+(?:yet\s+)?"
    r"(?:fixed|fix|corrected|correct|addressed|address|patched|patch|repaired|repair)\s+"
    r"(?:either|both|any|it|them|that|this|those|these|the|one|neither|yet)\b"
    r"|\b(?:still|remains?|left|stays?)\s+unfixed\b"
    r"|\bneither\s+(?:is|was|has\s+been|one\s+is)\s+(?:yet\s+)?fixed\b"
    r"|\b(?:is|are)\s+(?:still\s+)?not\s+(?:yet\s+)?fixed\b"
    r"|\bnot\s+fixed\s+yet\b",
    re.IGNORECASE,
)

UNCHECKED_RE = re.compile(
    r"\bas\s+far\s+as\s+i\s+(?:know|can\s+tell|recall|remember)\b"
    r"|\b(?:i|we)\s+(?:haven'?t|have\s+not|did\s+not|didn'?t)\s+(?:yet\s+)?"
    r"(?:checked|check|verified|verify|confirmed|confirm|looked\s+it\s+up|looked\s+that\s+up)\b"
    r"|\bwithout\s+(?:having\s+)?(?:checked|checking|verifying|looking\s+it\s+up)\b"
    r"|\bnot\s+(?:yet\s+)?(?:checked|verified)\s+(?:that|this|it)\s+against\b",
    re.IGNORECASE,
)

# A check only a run can make, in the same sentence ("I haven't verified it in game").
UNCHECKED_RUNTIME_RE = re.compile(
    r"\bin[- ]game\b|\bruntime\b|\blive\b|\blaunch(?:ed|ing)?\b|\brun(?:ning)?\s+(?:it|the\s+game)\b"
    r"|\bon\s+hardware\b|\bthe\s+next\s+run\b|\ba\s+(?:live\s+)?run\b|\bon\s+ci\b|\bin\s+ci\b"
    # A condition only a multiplayer run produces (scripts/audit-diagnosis-signal-false-positives.py
    # --rule=unchecked).
    r"|\bpeers?\b|\bonly\s+(?:happens|occurs|fires|shows\s+up)\b",
    re.IGNORECASE,
)

unfixed = ""
unchecked = ""
if runs:
    closing_unf = scrub(runs[-1])
    for sentence in closing_sentences(closing_unf):
        if not unfixed and UNFIXED_RE.search(sentence):
            unfixed = quote(sentence)
        if not unchecked and UNCHECKED_RE.search(sentence) and not UNCHECKED_RUNTIME_RE.search(sentence):
            unchecked = quote(sentence)

# --- (3) the user asked ------------------------------------------------------------------------
# `split_turns` keeps no prompt, so it is the last real user prompt in the transcript.
def prompt_text(ev):
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    parts = []
    for block in content or []:
        if isinstance(block, dict) and block.get("type") == "text":
            parts.append(block.get("text") or "")
        elif isinstance(block, str):
            parts.append(block)
    return "\n".join(parts)


prompt = ""
try:
    for ev in events:
        if scan.is_real_user_prompt(ev):
            prompt = prompt_text(ev)
except Exception:
    prompt = ""
asked = bool(re.search(r"\?", prompt)) or bool(
    re.match(
        r"\s*(?:why|what|how|when|where|which|who|is|are|was|were|does|do|did|can|could|should"
        r"|would|explain|tell\s+me)\b",
        prompt,
        re.IGNORECASE,
    )
)

# The prompt forbade the change; a bare question is not this.
nofix = bool(re.search(
    r"\b(?:don'?t|do\s+not|without)\s+(?:fix|fixing|change|changing|edit|editing|touch|touching)\b"
    r"|\bjust\s+(?:explain|tell\s+me|report|list|describe)\b"
    r"|\bno\s+(?:edits|changes|fixes)\b"
    r"|\bread[- ]only\b",
    prompt,
    re.IGNORECASE,
))


# --- (4) a genuine blocker ---------------------------------------------------------------------
BLOCKER_RE = re.compile(
    r"\bblocked\b|\bblocker\b|\bcannot\s+proceed\b"
    r"|\bcan(?:no|')?t\s+(?:proceed|run|test|verify|build|launch|start)\b"
    r"|\brequires?\s+(?:sudo|root|approval|a\s+game|a\s+live|the\s+game|physical|credentials|network)\b"
    r"|\bneeds?\s+(?:sudo|root|approval|a\s+game|a\s+live|the\s+game\s+running)\b"
    r"|\bwaiting\s+on\s+(?:you|the\s+user|the\s+build|the\s+gate|ci)\b",
    re.IGNORECASE,
)
try:
    blocked = bool(BLOCKER_RE.search(message)) or scan.blocked_on_user(message)
except Exception:
    blocked = bool(BLOCKER_RE.search(message))

# --- (5) work already in flight -----------------------------------------------------------------
# For the handback arm: a running subagent or background build is carrying the work. Same helper
# as the idle-hold and described-next-step signals.
try:
    carried = bool(scan.live_background_work(events))
except Exception:
    carried = False

if not hit and not promise and not handback and not unread and not deferral and not unfixed \
        and not unchecked:
    sys.exit(0)

print(
    "DIAGFACTS|diagnosis={}|fixed={}|asked={}|blocked={}|promise={}|edited={}"
    "|handback={}|handbackkind={}|userneed={}|didwork={}|extblocked={}|carried={}"
    "|unread={}|consulted={}|future={}|deferral={}|committed={}"
    "|unfixed={}|unchecked={}|nofix={}".format(
        hit or "",
        int(fixed),
        int(asked),
        int(blocked),
        promise,
        int(edited),
        handback,
        handback_kind,
        int(userneed),
        int(didwork),
        int(extblocked),
        int(carried),
        unread,
        int(consulted),
        int(future),
        deferral,
        int(committed),
        unfixed,
        unchecked,
        int(nofix),
    )
)
PY
