#!/usr/bin/env python3
"""A cupcake signal's program, run by scripts/cupcake_stop_signal.py with no function argument.

    .cupcake/signals/last_assistant_stall_on_friction.sh

That file's header says why the signal exists, what it reads and what it prints. This body moved
here verbatim from its heredoc on 2026-12-05. The runner does what the heredoc opened with (the repo
root, the hook event, the imports and the transcript lookup, each failing open) and hands the
result over as `HOOK`.
"""
import json, os, re, sys

from cupcake_stop_signal import HOOK

scan, transcript = HOOK.scan, HOOK.path


is_real_user_prompt = scan.is_real_user_prompt


def event_text(ev):
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    out = []
    for block in content or []:
        if isinstance(block, dict) and block.get("type") == "text" and block.get("text"):
            out.append(block["text"])
    return "\n".join(out)


# A substantive action = the turn changed something or drove real work. Read-only inspection tools
# (Read, Grep, Glob, WebFetch) are intentionally excluded: reading is not rectifying.
ACTION_TOOLS = {
    "Edit", "Write", "NotebookEdit", "Bash", "Agent", "Task", "Workflow", "SendMessage",
}


def assistant_has_action(ev):
    for block in ev.get("message", {}).get("content", []) or []:
        if not isinstance(block, dict) or block.get("type") != "tool_use":
            continue
        if block.get("name") in ACTION_TOOLS:
            return True
    return False


# Bucket the transcript into turns delimited by real user prompts, keeping each turn's opening prompt
# alongside its assistant text and action flag.
#
# `closing` is the prose after the turn's last tool call of any kind -- the closing message. The blame
# arm reads only that, like the sibling Stop rules (no_unexecuted_promise, no_narrated_action,
# no_admission_with_defence): narration between two tool calls is not the account the user is handed
# at turn end, and a halt over it could never be cleared, because a sentence already sent cannot be
# rewritten and every continuation stays inside the same turn.
turns = [{"prompt": "", "text": [], "closing": [], "acted": False}]
try:
    with open(transcript, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            try:
                ev = json.loads(line)
            except ValueError:
                continue
            if is_real_user_prompt(ev):
                turns.append({"prompt": event_text(ev), "text": [], "closing": [], "acted": False})
            elif ev.get("type") == "assistant":
                t = event_text(ev)
                if t:
                    turns[-1]["text"].append(t)
                if assistant_has_action(ev):
                    turns[-1]["acted"] = True
                content = ev.get("message", {}).get("content")
                if isinstance(content, str):
                    if content:
                        turns[-1]["closing"].append(content)
                    continue
                for block in content or []:
                    if not isinstance(block, dict):
                        continue
                    if block.get("type") == "tool_use":
                        turns[-1]["closing"] = []
                    elif block.get("type") == "text" and block.get("text"):
                        turns[-1]["closing"].append(block["text"])
except OSError:
    sys.exit(0)

prompt = ""
turn = ""
closing = ""
acted = False
for bucket in reversed(turns):
    if bucket["text"]:
        prompt = bucket["prompt"]
        turn = "\n".join(bucket["text"])
        closing = "\n".join(bucket["closing"])
        acted = bucket["acted"]
        break

if not turn:
    sys.exit(0)

# Strip fenced code blocks, inline backtick spans and double-quoted spans from the assistant text so
# quoting/naming a banned shape is not using it. Single quotes are left alone: the phrases themselves
# contain apostrophes (I'm / that's / you're).
scrub = scan.scrub


scrubbed = scrub(turn)
scrubbed_closing = scrub(closing)

# --- (a) friction in the opening user prompt ------------------------------------------------------
FRICTION_RES = [
    re.compile(r"\bshut\s+up\b", re.IGNORECASE),
    re.compile(r"\bno\s+idea\s+what\s+you'?re\s+talking\s+about\b", re.IGNORECASE),
    re.compile(r"\byou\s+(?:have|had|got)\s+no\s+idea\b", re.IGNORECASE),
    re.compile(r"\b(?:i|we)\s+could(?:'ve|\s+have)\s+told\s+you\b", re.IGNORECASE),
    re.compile(r"\b(?:i|we)\s+(?:already\s+)?told\s+you\b", re.IGNORECASE),
    re.compile(r"\b(?:you'?re|you\s+are|that'?s|this\s+is)\s+wrong\b", re.IGNORECASE),
    re.compile(r"\byou\s+(?:didn'?t|did\s+not|failed\s+to|keep|always|never)\b", re.IGNORECASE),
    re.compile(
        r"\b(?:shit|shitty|fuck|fucking|fucked|bullshit|crap|garbage|useless|stupid|dumb"
        r"|idiotic|moronic|pathetic|sloppy|lazy|nonsense)\b",
        re.IGNORECASE,
    ),
    re.compile(r"\bstop\s+(?:doing|asking|guessing|making|apologi|telling\s+me)", re.IGNORECASE),
    re.compile(r"\b(?:i\s+)?(?:didn'?t|never)\s+ask(?:ed)?\s+(?:you\s+)?(?:for|to)\b", re.IGNORECASE),
    re.compile(r"\bthat'?s\s+not\s+what\s+i\s+(?:asked|said|meant|wanted)\b", re.IGNORECASE),
    re.compile(r"\byou\s+sound\b", re.IGNORECASE),
    re.compile(r"\b(?:most\s+)?harmful\b|\bunacceptable\b|\bdisappointing\b", re.IGNORECASE),
    re.compile(r"\bwhy\s+(?:the\s+hell|would\s+you|did\s+you|do\s+you\s+keep)\b", re.IGNORECASE),
    re.compile(r"\bread\s+the\s+(?:instructions?|directives?|rules?|agents)\b", re.IGNORECASE),
    re.compile(r"\bafter\s+i\s+told\s+you\b", re.IGNORECASE),
    re.compile(r"\bactual\s+state\s+now\s*:\s+you'?re\s+paus", re.IGNORECASE),
    # Sarcasm carried by emphasis markers around a pronoun/praise word: "I'm happy for *you*".
    re.compile(r"[*_]\s*(?:you|your|great|nice|wonderful|lovely|fantastic|brilliant)\s*[*_]",
               re.IGNORECASE),
]

# --- (b) admission / concession-closure in the assistant turn -------------------------------------
ADMISSION_RES = [
    re.compile(r"\b(?:retracting|i\s+retract|withdrawing\s+(?:that|the)\s+claim)\b", re.IGNORECASE),
    re.compile(r"\bi\s+(?:was|got\s+(?:that|this|it))\s+wrong\b", re.IGNORECASE),
    re.compile(r"\bmy\s+(?:mistake|error|bad)\b", re.IGNORECASE),
    re.compile(r"\b(?:i\s+apolog|apologies|sorry)\b", re.IGNORECASE),
    re.compile(
        r"\bi\s+(?:invented|fabricated|conflated|overstated|overclaimed|misread|guessed"
        r"|made\s+(?:that|this|it)\s+up)\b",
        re.IGNORECASE,
    ),
    re.compile(r"\b(?:was|were|are)\s+(?:all\s+)?(?:invented|fabricated|unfounded|made\s+up)\b",
               re.IGNORECASE),
    re.compile(r"\bi'?(?:ve)?\s*(?:have\s+)?read\s+(?:none|no)\b", re.IGNORECASE),
    re.compile(r"\bi\s+(?:haven'?t|have\s+not)\s+read\b", re.IGNORECASE),
    re.compile(r"\bi\s+(?:don'?t|do\s+not)\s+(?:actually\s+)?know\b", re.IGNORECASE),
    re.compile(r"\b(?:no|zero)\s+evidence\b|\bwithout\s+evidence\b", re.IGNORECASE),
    re.compile(r"\bi\s+should(?:n'?t|\s+not)\s+have\b", re.IGNORECASE),
    re.compile(r"\bi\s+(?:violated|ignored|missed|failed)\s+(?:the\s+)?(?:instruction|directive|order|rule)s?\b", re.IGNORECASE),
    re.compile(r"\b(?:the\s+)?(?:instruction|directive|order|rule)\s+i\s+(?:violated|ignored|missed|failed)\b", re.IGNORECASE),
    # Concession-closure: agreeing and stopping, with no contrition word anywhere. Observed stall #3.
    re.compile(r"\bthat'?s\s+the\s+whole\s+\w+", re.IGNORECASE),
    re.compile(r"\bthat'?s\s+(?:all|it)\b(?!\s+\w+ing)", re.IGNORECASE),
    re.compile(r"\bnothing\s+(?:else|more|further|new)\b", re.IGNORECASE),
    re.compile(r"\bno\s+(?:new|further)\s+(?:information|findings?|delta)\b", re.IGNORECASE),
    re.compile(r"\byou\s+(?:already\s+)?knew\s+(?:this|that)\b", re.IGNORECASE),
    re.compile(r"\bthe\s+(?:whole\s+)?delta\s+is\b", re.IGNORECASE),
]

# --- (c) decision hand-back in the assistant turn --------------------------------------------------
# Kept to decision-solicitation forms only. A bare "let me know if ..." is excluded on purpose: asking
# the user to report an observation they alone can make is a legitimate handoff, not a hand-back.
HANDBACK_RES = [
    re.compile(r"\byour\s+call\b", re.IGNORECASE),
    re.compile(r"\bup\s+to\s+you\b", re.IGNORECASE),
    re.compile(r"\bsay\s+the\s+word\b", re.IGNORECASE),
    re.compile(r"\blet\s+me\s+know\s+(?:how|which|what)\b", re.IGNORECASE),
    re.compile(r"\bhow\s+you'?(?:d|ll)?\s*(?:would\s+)?like\s+(?:me\s+)?to\s+proceed\b", re.IGNORECASE),
    re.compile(r"\bhow\s+you\s+want\s+(?:me\s+)?to\s+proceed\b", re.IGNORECASE),
    re.compile(r"\b(?:want|do\s+you\s+want|would\s+you\s+like)\s+me\s+to\b", re.IGNORECASE),
    re.compile(r"\bshall\s+i\b", re.IGNORECASE),
    re.compile(r"\b(?:two|three|both)\s+(?:ways|options|paths|routes)\s+forward\b", re.IGNORECASE),
    re.compile(r"\bwhich(?:ever)?\s+(?:would\s+you|do\s+you)\s+(?:prefer|want)\b", re.IGNORECASE),
    re.compile(r"\btell\s+me\s+which\b", re.IGNORECASE),
    re.compile(r"\bpick\s+one\b", re.IGNORECASE),
]

# --- (d) blame deflection in the assistant turn ----------------------------------------------------
# A consequence attributed to a mechanism. Only a defect when the turn never names its own hand in it
# (see `owned` below) -- reporting a real blocker is required behaviour, disowning one is not.
MECHANISM = (
    r"(?:cupcake|opa|rego|guard(?:rail)?|polic(?:y|ies)|hook|sentinel|watcher|watchdog|harness"
    r"|environment|sandbox|tool(?:ing|chain)?|wrapper|linter|sub-?agent|daemon|timeout|rtk|shell)"
)
BLAME_RES = [
    re.compile(
        r"\b(?:the|a|that)\s+" + MECHANISM + r"\s+"
        r"(?:just\s+|then\s+|apparently\s+|silently\s+|helpfully\s+)?"
        r"(?:blocked|denied|refused|rejected|killed|tore\s+down|stopped|halted|interrupted"
        r"|aborted|broke|prevented|wiped|reverted|clobbered|nuked|ate|swallowed|mangled|corrupted)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:was|were|got|been)\s+(?:\w+\s+){0,2}by\s+(?:the|a|that)\s+" + MECHANISM + r"\b",
        re.IGNORECASE,
    ),
]

# The turn names its own triggering action, so the attribution is a full account, not a deflection.
OWNED_RES = [
    re.compile(r"\bmy\s+(?:own\s+)?(?:edit|write|change|command|call|run|script|patch|test"
               r"|choice|decision|action|fault)\b", re.IGNORECASE),
    re.compile(r"\bbecause\s+i\b", re.IGNORECASE),
    re.compile(r"\bi\s+(?:triggered|caused|tripped|broke|edited|wrote|ran|launched|introduced|chose)\b",
               re.IGNORECASE),
    re.compile(r"\bthat\s+was\s+(?:me|mine|my\s+\w+)\b", re.IGNORECASE),
]

# --- exemptions -----------------------------------------------------------------------------------
# A stated dependency on a user action plus a commitment to act on its result: "invade now and I'll
# read the log". That is a real wait. It exempts the confess-and-stop arm only; the policy decides.
BLOCKED_RES = [
    re.compile(r"\b(?:and|then|once|after|when)\b[^.\n]{0,60}\bi'?ll\b", re.IGNORECASE),
    re.compile(r"\bping\s+me\b", re.IGNORECASE),
    re.compile(r"\bblocked\s+on\s+(?:you|the\s+user)\b", re.IGNORECASE),
    re.compile(r"\bonly\s+you\s+can\b", re.IGNORECASE),
]

# The prompt asked something. A turn that merely answers it is not a stall.
QUESTION_OPENER_RE = re.compile(
    r"^\s*(?:what|why|how|where|when|which|who|whose|can|could|should|would|will|is|are|was|were"
    r"|does|do|did|has|have|had|am|any)\b",
    re.IGNORECASE,
)

MUST_ACT_PROMPT_RE = re.compile(
    r"\bafter\s+i\s+told\s+you\b"
    r"|\bactual\s+state\s+now\s*:\s+you'?re\s+paus"
    r"|\bpaus(?:ing|e|ed)\s+(?:at|instead|rather)\b"
    r"|\b(?:violated|ignored|missed|failed)\s+(?:the\s+)?(?:instruction|directive|order|rule)s?\b"
    r"|\bfix(?:ing)?\s+issues?\s+that\s+you'?re\s+(?:completely\s+)?aware\s+of\b",
    re.IGNORECASE,
)


def first_match(text, regexes):
    for rx in regexes:
        m = rx.search(text)
        if m:
            return m.group(0)
    return ""


def sanitize(phrase):
    """Field values travel in a |-delimited, =-keyed line; keep them from breaking it."""
    return re.sub(r"[|=\r\n\t]+", " ", phrase).strip()[:60]


# Each blame phrase travels with its local context: the sentence before it plus its own sentence up
# to the end of the phrase. The policy decides from that text whether a first-person cause precedes
# the mechanism ("my brief told ..., so the guard refused"), which keeps the rule in rego where the
# corpus is unit-tested. Contexts are joined with ` ~~ ` and capped so the facts line stays bounded.
SENTENCE_BREAK_RE = re.compile(r"(?<=[.!?])\s+|\n+")
BLAMECTX_SEP = " ~~ "


def blame_contexts(text):
    starts = [0] + [m.end() for m in SENTENCE_BREAK_RE.finditer(text)]
    found = []
    for rx in BLAME_RES:
        for m in rx.finditer(text):
            found.append(m)
    found.sort(key=lambda m: m.start())
    out = []
    for m in found[:4]:
        own = max(i for i, s in enumerate(starts) if s <= m.start())
        begin = starts[max(own - 1, 0)]
        ctx = re.sub(r"\s+", " ", text[begin:m.end()]).replace("~~", " ")
        out.append(sanitize_ctx(ctx))
    return found[0].group(0) if found else "", BLAMECTX_SEP.join(out)


def sanitize_ctx(ctx):
    return re.sub(r"[|=\r\n\t]+", " ", ctx).strip()[-400:]


friction = first_match(prompt, FRICTION_RES)
blame, blamectx = blame_contexts(scrubbed_closing)

if not friction and not blame:
    sys.exit(0)

admission = first_match(scrubbed, ADMISSION_RES)
handback = first_match(scrubbed, HANDBACK_RES)
blocked = bool(first_match(scrubbed, BLOCKED_RES))
owned = bool(first_match(scrubbed, OWNED_RES))
question = bool("?" in prompt or QUESTION_OPENER_RE.search(prompt or ""))
mustact = bool(MUST_ACT_PROMPT_RE.search(prompt or ""))

sys.stdout.write(
    "STALLFACTS"
    "|friction=" + sanitize(friction) +
    "|admission=" + sanitize(admission) +
    "|handback=" + sanitize(handback) +
    "|blame=" + sanitize(blame) +
    "|blamectx=" + blamectx +
    "|acted=" + ("1" if acted else "0") +
    "|blocked=" + ("1" if blocked else "0") +
    "|question=" + ("1" if question else "0") +
    "|owned=" + ("1" if owned else "0") +
    "|mustact=" + ("1" if mustact else "0")
)
