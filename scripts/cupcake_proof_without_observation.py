#!/usr/bin/env python3
"""A cupcake signal's program, run by scripts/cupcake_stop_signal.py with no function argument.

    .cupcake/signals/last_assistant_proof_without_observation.sh

That file's header says why the signal exists, what it reads and what it prints. This body moved
here verbatim from its heredoc on 2026-12-05. The runner does what the heredoc opened with (the repo
root, the hook event, the imports and the transcript lookup, each failing open) and hands the
result over as `HOOK`.

    python3 scripts/cupcake_proof_without_observation.py --selftest

runs the claim classifier over fixed sentences and exits 1 on any mismatch.
"""
import os, re, sys

SELFTEST = sys.argv[1:] == ["--selftest"]

if SELFTEST:
    import cupcake_turn_scan as scan
else:
    from cupcake_stop_signal import HOOK

    scan = HOOK.scan


scrub = scan.scrub


# --- (1) the closing prose called something proven ---------------------------------------------
# One word, chosen by measurement rather than by symmetry. Running this signal over the 3,707 real
# turns in ~/.claude/projects/-home-banon-projects-er-mods-rs/*.jsonl:
#
#   proven                          122 halts   3.3% of turns
#   proven + proved                 174 halts   4.7%
#   proven + proved + proves        233 halts   6.3%
#   the whole family, incl. `proof` 349 halts   9.4%
#
# The other forms are ordinary reasoning vocabulary here ("an excused gate proves nothing", "RE
# proved that class is 960 bytes"), and none calls a runtime feature proven.
PROOF_RE = re.compile(r"\bproven\b", re.IGNORECASE)

# Written after the match, within the same sentence, and turning it into an admission of absence.
FORWARD_NEG = re.compile(r"\b(?:isn'?t|aren'?t|nothing|not\s+yet)\b", re.IGNORECASE)

# A determiner in front and a noun behind make it an adjective ("a proven exception"); the
# predicative "is proven" keeps a verb in front.
DETERMINERS = {"a", "an", "the", "this", "that", "these", "those", "some", "any", "its", "our",
               "their", "your", "my", "more", "most", "less", "another", "each", "every"}

# Words that turn an occurrence into a disclaimer. Checked over the five tokens before the match,
# with punctuation and hyphens flattened to spaces so "has not been runtime-proven" is caught.
#
# No entry may be ordinary description within five tokens: "short" would swallow "The short
# animation is proven", and "far" is left out likewise.
NEGATORS = {
    "not", "never", "no", "none", "nothing", "cannot", "cant", "isnt", "arent", "wasnt", "werent",
    "hasnt", "havent", "hadnt", "doesnt", "dont", "didnt", "wont", "without", "yet", "hardly",
    "barely", "nowhere", "lacks", "lacking", "absent", "neither", "nor",
    # Modal and reported forms. "can be proven", "would be proven", "stop me calling that proven",
    # "rather than proven from the binary" all discuss the word instead of claiming it. "be" is the
    # cheap discriminator and "been" deliberately is not one, so "has been proven" still counts.
    "be", "can", "could", "would", "should", "might", "may", "whether",
    "rather", "instead", "calling", "call", "deemed", "considered", "stop", "stops",
}

TOKEN_CHARS = set(
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_./-"
)


def whole_token(text, start, end):
    """The path/slug token the match sits inside, e.g. `proven` inside `docs/proven.md`.

    Trailing and leading separators are trimmed, because sentence punctuation is made of the same
    characters a path is. Without the trim, `proven.` at the end of a sentence reads as a path token
    and every closing claim in the corpus goes silently unjudged -- measured while writing this.
    """
    i = start
    while i > 0 and text[i - 1] in TOKEN_CHARS:
        i -= 1
    j = end
    while j < len(text) and text[j] in TOKEN_CHARS:
        j += 1
    return text[i:j].strip("./-_")


def line_of(text, pos):
    start = text.rfind("\n", 0, pos) + 1
    end = text.find("\n", pos)
    return text[start:] if end < 0 else text[start:end]


def countable(text, m):
    token = whole_token(text, m.start(), m.end())
    if any(c in token for c in "/._"):
        return False  # a path or an identifier is a name, not a claim
    if token.count("-") >= 2:
        return False  # a slug such as a bd memory key, or proof-of-concept
    if line_of(text, m.start()).lstrip().startswith("|"):
        return False  # a markdown table cell, most often the bare column label
    if text[m.end():m.end() + 12].lower().lstrip().startswith("of concept"):
        return False
    if FORWARD_NEG.search(text[m.end():m.end() + 40]):
        return False  # "what is proven and what isn't" is an honest split, not a claim
    window = re.sub(r"[^A-Za-z']+", " ", text[max(0, m.start() - 70):m.start()])
    tokens = [t.replace("'", "").lower() for t in window.split()][-5:]
    if tokens and tokens[-1] in DETERMINERS and re.match(r"[\s*_]+[A-Za-z]", text[m.end():m.end() + 4]):
        return False  # attributive: an adjective describing a thing, not a claim about a run
    return not any(t in NEGATORS for t in tokens)


sentence_span = scan.sentence_span


clause = scan.clause


# `scripts/er-frida-evidence.py --check` prints its verdict as an uppercase word, `PROVEN ...` or
# `UNPROVEN ...` (the second has no word boundary before "proven" and never matches PROOF_RE).
# Quoting that verdict reports what a tool printed, not an outcome seen in the game: a closing that
# ended "`--check --crate` now says `PROVEN`" (unquoted in the original) was halted for it. Only the
# uppercase word is exempted, and only when the sentence marks it as output: a reporting verb right
# before it, the verdict's own fields after it, or the sentence naming the tool. "the fix is proven"
# still counts, and so does the uppercase word with none of those beside it.
VERDICT_REPORT_VERBS = {
    "says", "said", "say", "prints", "printed", "print", "reports", "reported", "returns",
    "returned", "outputs", "output", "shows", "showed", "shown", "reads", "read", "answers",
    "answered", "gives", "gave", "verdict", "emits", "emitted",
}
VERDICT_TAIL = re.compile(r"\s+(?:static|telemetry|waiver|frida|crate=)")
VERDICT_TOOL = re.compile(r"er-frida-evidence|--check\b")


def blank(m):
    """A scrubbed span as whitespace of the same length, so offsets match the raw text."""
    return re.sub(r"\S", " ", m.group(0))


def frida_verdict(raw, closing, m):
    """True when match `m` in `closing` (`raw` scrubbed to one space per span) quotes the
    er-frida-evidence verdict word."""
    if m.group(0) != "PROVEN":
        return False
    window = re.sub(r"[^A-Za-z']+", " ", closing[max(0, m.start() - 40):m.start()])
    if any(t.lower() in VERDICT_REPORT_VERBS for t in window.split()[-2:]):
        return True
    if VERDICT_TAIL.match(closing, m.end()):
        return True
    # The tool's name is usually backticked, which the scrub removed. Find the same occurrence in
    # an offset-preserving scrub, take its sentence there (so a dot inside a path or a backticked
    # span does not end it), and look for the name in the raw text of that sentence.
    nth = sum(1 for p in re.finditer(r"\bPROVEN\b", closing) if p.start() < m.start())
    masked = scrub(raw, repl=blank)
    found = list(re.finditer(r"\bPROVEN\b", masked))
    if nth >= len(found):
        return False
    start, end = sentence_span(masked, found[nth].start())
    return bool(VERDICT_TOOL.search(raw[start:end]))


def claim_in(raw):
    """The clause of the last counted proof claim in closing prose `raw`, or None."""
    closing = scrub(raw)
    hit = None
    for m in PROOF_RE.finditer(closing):
        if countable(closing, m) and not frida_verdict(raw, closing, m):
            hit = clause(closing, m)
    return hit


def selftest():
    cases = [
        # (closing prose, should it count as a claim)
        ("The waivers you ran in split 2170 are recorded (`exit=0`, and `--check --crate` now says "
         "PROVEN).", False),
        ("`python3 scripts/er-frida-evidence.py --check --crate er-npc-summons` prints PROVEN now.",
         False),
        ("The gate now reads PROVEN waiver crate=er-npc-summons.", False),
        ("I ran `scripts/er-frida-evidence.py --check` and it is PROVEN for er-npc-summons.", False),
        ("It answered UNPROVEN no-evidence-for-crate.", False),
        ("The fix is proven.", True),
        ("The fix is PROVEN.", True),
        ("The waivers are recorded, and the fix is proven.", True),
        ("The check passed. The fix is PROVEN.", True),
        ("`--check` says PROVEN, and the animation fix is proven.", True),
        ("The short animation is proven -- the DLL loaded and the address translated.", True),
    ]
    bad = 0
    for text, want in cases:
        got = claim_in(text) is not None
        ok = got == want
        bad += not ok
        print(("ok   " if ok else "FAIL ") + f"claim={int(got)} want={int(want)}: {text}")
    print("selftest: " + ("all passed" if not bad else f"{bad} failed"))
    return 1 if bad else 0


if SELFTEST:
    sys.exit(selftest())


turn = scan.last_text_turn(scan.split_turns(scan.load_events(HOOK.path)))
if turn is None:
    sys.exit(0)

# A turn that kept going past its last prose did not end on that prose.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)

runs = turn.text_runs
hit = claim_in(runs[-1]) if runs else None
if not hit:
    sys.exit(0)

# --- (2) did the turn cite something that watched it happen? -----------------------------------
# Searched over the whole turn's prose with nothing stripped: a run id usually arrives inside a
# fenced block, and this half is meant to fail toward silence.
OBSERVED_RE = re.compile(
    r"\bbr-\d{8}-\d{6}-[0-9a-f]{4}\b"                                    # a launcher run id
    r"|er-me3-runs"                                                      # the run artifact tree
    r"|\boracle_[a-z0-9_]+"                                              # a named in-process oracle
    r"|\bscreenshot\b"
    r"|\bpixel[-\s]?diff"
    r"|\.(?:jpe?g|png)\b"
    r"|\b(?:the\s+user|you)\s+(?:saw|watched|confirmed)\b"
    r"|\b(?:observed|watched|saw|seen|visible|appeared|rendered|displayed)\b[^.\n]{0,60}"
    r"\b(?:in[-\s]?game|on[-\s]screen|in\s+the\s+game|live\s+run)\b"
    r"|\b(?:in[-\s]?game|on[-\s]screen|in\s+the\s+game)\b[^.\n]{0,60}"
    r"\b(?:observed|watched|saw|seen|visible|appeared|rendered|displayed)\b",
    re.IGNORECASE,
)

observed = bool(OBSERVED_RE.search(turn.text))

print("PROOFFACTS|claim={}|observed={}".format(hit, int(observed)))
