#!/usr/bin/env bash
# Cupcake signal: last_assistant_ask_without_receiver
#
# Emits `ASKNORECEIVER:<sentence>` when the closing prose of the last assistant turn asks the user
# for an action or an event the agent means to observe, and nothing is armed that would wake the
# agent when it happens. Empty otherwise (fail-open).
#
# User directive 2026-10-02: asking for something means already being armed to receive it.
#
# Receivers, read from the transcript the Stop hook names (cupcake_turn_scan.hook_transcript):
#   * a Monitor whose result said "Monitor started", not finished or stopped since;
#   * a `run_in_background` Bash that waits for something and exits (an `until`/`while` loop,
#     `inotifywait`, `grep -m`, `tail -f | grep -m`), still running. A job that merely runs (a
#     watcher, a build, a server) is not one: its exit is not the awaited event.
# Whether a task still runs comes from `cupcake_turn_scan.running_background_tasks`, which reads a
# finished notification in every carrier the harness uses.
#
# An ask for a change on GitHub (user correction 2026-11-28: mark ready, approve, merge, re-run, ...
# about a PR, CI, a workflow or a repository; EXTERNAL_ACTION_RE, EXTERNAL_OBJECT_RE) is answered
# only by a live wait that polls GitHub (POLL_CMD_RE) and names one of the PR numbers the ask or the
# sentence before it names. The tag is then `ASKNORECEIVER:EXTERNAL:<sentence>`. A `for n in <PR
# numbers>` loop names its list in each call that reads `$n`, and a PR the text names as already
# merged or closed is not one the ask names.
#
# A hand-over split (scripts/kitty-user-command.py) whose command runs `gh pr ready|merge|close|
# reopen` is such an ask whatever the prose says, while it is open (not consumed or closed) and its
# status file holds no `exit=` line (cupcake_ready_ask_link.github_change_splits). A Monitor on that
# status file is no receiver for it: the user can make the change outside the split.
#
# Exempt: an ask answered by the user's typed reply (a judgement, preference, decision, approval,
# credential, something to paste, what they see with no oracle, what they know or can perceive),
# and "I need its <output>" on a line naming a running task, with no "you" (TASK_OUTPUT_NEED_RE).
#
# Only the closing prose run is scanned; quoted, backticked and fenced spans are stripped.
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
python3 - <<'PY' 2>/dev/null || true
import json, os, re, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
except Exception:
    sys.exit(0)

path = scan.hook_transcript()
if not path:
    sys.exit(0)

events = scan.load_events(path)
turn = scan.last_text_turn(scan.split_turns(events))
if turn is None or not turn.text_runs:
    sys.exit(0)
closing = turn.text_runs[-1]

# Background tasks still running as the turn ends, matched as whole tokens. See TASK_OUTPUT_NEED_RE.
_running_ids = sorted({t.task_id for t in scan.running_background_tasks(events) if t.task_id},
                      key=len, reverse=True)
RUNNING_ID_RE = re.compile(
    r"(?<![A-Za-z0-9_-])(?:" + "|".join(map(re.escape, _running_ids)) + r")(?![A-Za-z0-9_-])"
) if _running_ids else None

# --- the ask -----------------------------------------------------------------------------------

def scrub(text):
    text = re.sub(r"```.*?```", " ", text, flags=re.DOTALL)
    if RUNNING_ID_RE is not None:
        # "(task `b2mrgwhrl`)" names the task as surely as the bare id does; keep the id itself.
        text = re.sub(r"`(" + RUNNING_ID_RE.pattern + r")`", r"\1", text)
    text = re.sub(r"`[^`\n]*`", " ", text)
    text = re.sub(r'"[^"\n]*"', " ", text)
    text = re.sub(r"[“][^”\n]*[”]", " ", text)
    return text.replace("’", "'")

_NOT_PAST = r"(?!said\b|asked\b|wrote\b|mentioned\b|told\b|were\b|was\b|did\b|meant\b|described\b)"

# A bare simple past after a temporal "you" narrates ("As soon as you opened your world, ...").
# "once you've opened" still asks, and so do present verbs ending in -ed ("need", "proceed").
_SIMPLE_PAST = (
    r"(?!(?!(?:need|feed|proceed|succeed|exceed|bleed|breed|heed|seed|speed|weed|shed|shred|embed"
    r"|wed|bed)\b)\w+ed\b)"
    r"(?!(?:went|ran|came|got|made|took|saw|left|began|brought|bought|caught|chose|drew|drove|fell"
    r"|fought|found|gave|held|kept|knew|lost|met|paid|rode|rose|sent|sat|spoke|stood|struck|swung"
    r"|threw|thought|understood|woke|won|had)\b)"
)

ASK_RE = re.compile(
    r"\bneed\s+you\s+to\b"
    # Matches "I need the game's point-light creation API" too: only the noun says whether the
    # agent fetches it or the user causes it.
    r"|\bi(?:'d|\s+would|\s+still)?\s+need\s+(?!to\b|nothing\b|no\b|not\b)\w+"
    r"|\bwhat\s+i\s+need\b"
    # Not inside a hyphenated word (release-please).
    r"|(?<![\w-])please\s+\w+"
    r"|\b(?:let|tell|ping|show)\s+me\s+(?:know\s+)?(?:when|once|after|as\s+soon\s+as|whether\s+it|if\s+it)\b"
    # Not after a negation ("I wasn't waiting for you to run it").
    r"|(?<!\bnot\s)(?<!n't\s)\bwaiting\s+(?:on|for)\s+you\b"
    # A temporal "you" clause asks only leading a sentence or clause ("Once you open it, ...") or
    # trailing a first-person clause ("I'll read the log when you finish"); mid-sentence it is
    # usually a game mechanic's generic player. A state form ("once you're broken") asks only when
    # the sentence also speaks in the first person.
    r"|(?:^[\s*•>-]*|[,;:–—(]\s*|\b(?:and|then|so)\s+)"
    r"(?:once|when|after|as\s+soon\s+as)\s+you(?:(?:'ve|\s+have)\s+|\s+(?!are\b)" + _SIMPLE_PAST + r")"
    + _NOT_PAST + r"\w+"
    r"|(?:^[\s*•>-]*|[,;:–—(]\s*|\b(?:and|then|so)\s+)"
    r"(?:once|when|after|as\s+soon\s+as)\s+you(?:'re|\s+are)\s+\w+"
    r"(?=[^.!?]*\b(?:i|i'll|i'm|i'd|me|my|we|we'll|us|our)\b)"
    r"|\b(?:i'll|i\s+will|i\s+can|we'll|we\s+will)\b[^.!?]*?\b(?:once|when|after|as\s+soon\s+as)\s+"
    r"you(?:(?:'re|'ve|\s+have|\s+are)\s+|\s+" + _SIMPLE_PAST + r")" + _NOT_PAST + r"\w+"
    r"|\b(?:can|could|would)\s+you\s+(?:please\s+)?\w+"
    r"|\bover\s+to\s+you\b|\byour\s+turn\b|\bin\s+your\s+court\b",
    re.IGNORECASE,
)

# Asks the user answers by typing a reply: no instrument could, or needs to, receive them.
EXEMPT_RE = re.compile(
    r"\blooks?\s+(?:right|good|ok|okay|correct|wrong|off|better|worse|fine|like)\b"
    r"|\bfeels?\b|\bprefer\w*\b|\bpreference\b|\bopinion\b|\bjudge?ment\b|\bthink\b"
    r"|\bwhich\s+(?:one|option|of|do\s+you|would\s+you)\b|\byou\s+want\b|\bwant\s+me\s+to\b"
    r"|\b(?:what|whether|if)\s+you\s+see\b|\bno\s+(?:\w+\s+){0,3}(?:oracle|semaphore)\b"
    r"|\bshould\s+i\b|\bshall\s+i\b|\bapprov\w*\b|\bsign[- ]?off\b|\bdecid\w*\b|\bdecision\b"
    r"|\byour\s+(?:call|choice)\b|\bconfirm\w*\b"
    r"|\bcredential\w*\b|\bpassword\b|\bpassphrase\b|\btoken\b|\b2fa\b|\botp\b|\blog\s*in\b|\bsign\s+in\b"
    r"|\bsudo\b|\bpurchase\b|\bpaste\b|\breply\s+with\b|\btype\s+(?:it|the|your)\b",
    re.IGNORECASE,
)

# A markdown table row is a description, never an ask.
TABLE_ROW_RE = re.compile(r"^[ \t]*\|.*$", re.MULTILINE)

# A temporal "you" clause whose consequent says what a rule permits or forbids describes a trigger.
# Only deontic consequents; the clause is blanked so another ask in the sentence is still seen.
RULE_CONDITIONAL_RE = re.compile(
    r"\b(?:once|when|after|as\s+soon\s+as)\s+you\b[^,;.!?]*,\s*"
    r"(?:the|a|an|this|that|its?|each|every|any|no|such)\b[^,;.!?]*?"
    r"\b(?:may|must|cannot|can't|can\s+only|(?:is|are|gets?)\s+(?:not\s+)?"
    r"(?:allowed|refused|blocked|denied|permitted|rejected|halted))\b",
    re.IGNORECASE,
)

# An ask for the user's typed reply ("I need your `authorize commit` reply", "please reply") needs no
# instrument. Blanked, not exempted, so "I need your reply once you've used the item" still asks.
TYPED_REPLY_ASK_RE = re.compile(
    r"\bi(?:'d|\s+would|\s+still)?\s+need\s+(?:your|the|an?|one|that|this)\s+"
    r"(?:[^\s.!?]+\s+){0,4}?"
    r"(?:reply|replies|answer|phrase|go-ahead|authori[sz]ation)\b"
    r"|\bplease\s+(?:reply|respond|answer)\b",
    re.IGNORECASE,
)

# The same ask with a pronoun ("so I need it twice, once per branch:"). "It" is the reply only when
# the message hands a reply phrase on a line of its own (HANDED_REPLY_LINE_RE, shared with the
# idle-hold signal), this or the previous sentence names the reply (REPLY_NOUN_RE), and only a
# clause boundary or a count follows. "I need it open" stays an ask.
HANDED_REPLY_LINE_RE = scan.HANDED_REPLY_LINE_RE
REPLY_NOUN_RE = re.compile(
    r"\b(?:reply|replies|answer|phrase|go-ahead|authori[sz]ation)\b", re.IGNORECASE
)
REPLY_PRONOUN_NEED_RE = re.compile(
    r"\bi(?:'d|\s+would|\s+still)?\s+need\s+(?:it|them|both)\b"
    r"(?=\s*(?:[,.;:!?)–—]|$|(?:twice|once|again|first|both|each|per|too|now)\b"
    r"|(?:\d+|one|two|three|four)\s+(?:more\s+)?times?\b))",
    re.IGNORECASE,
)
HANDS_REPLY_PHRASE = HANDED_REPLY_LINE_RE.search(closing) is not None

# A clause-leading temporal "you" with a reasoning verb ("once you count", "when you compare") and a
# main clause stating a fact ("three spells are strictly worse ...") is an argument's generic "you".
# Blanked only when the sentence names no first person and no instrument; an acting verb never is.
_REASONING_VERB = (
    r"(?:count(?:s|ed|ing)?|consider(?:s|ed|ing)?|factor(?:s|ed|ing)?|account(?:s|ed|ing)?"
    r"|compar(?:e|es|ed|ing)|weigh(?:s|ed|ing)?|includ(?:e|es|ed|ing)|add(?:s|ed|ing)?"
    r"|subtract(?:s|ed|ing)?|discount(?:s|ed|ing)?|normali[sz](?:e|es|ed|ing)|total(?:s|ed|ing)?"
    r"|look(?:s|ed|ing)?\s+at|t(?:ake|akes|aken|ook)\s+[^,;.!?]*?\binto\s+account)"
)
GENERIC_YOU_RE = re.compile(
    r"(?:^[\s*•>-]*|[,;:–—(]\s*|\b(?:and|then|so)\s+)"
    r"(?:once|when|after|as\s+soon\s+as)\s+you(?:'ve|\s+have)?\s+" + _REASONING_VERB
    + r"\b[^,;.!?]*,\s*"
    r"(?=(?:the|a|an|this|that|these|those|its?|their|each|every|any|all|both|no|none|only|most"
    r"|some|such|there|they|one|two|three|four|five|six|seven|eight|nine|ten|\d+|(?-i:[A-Z])\w*)\b)",
    re.IGNORECASE,
)
# "When you summon, the game sends ..." states how the game behaves for any player. Blanked like
# GENERIC_YOU_RE. Only "when" with a present verb: "once you summon" and "when you've summoned"
# wait for the user, as does a subject that is not the game's.
GAME_MECHANIC_YOU_RE = re.compile(
    r"(?:^[\s*•>-]*|[,;:–—(]\s*|\b(?:and|then|so)\s+)"
    r"when\s+you\s+(?!are\b|have\b)\w+\b[^,;.!?]*,\s*"
    r"(?=(?:the\s+(?:game|engine|server)|seamless|steam|elden\s+ring)\s+"
    r"(?:(?:only|still|also|just|then|always|never)\s+)?\w+s\b)",
    re.IGNORECASE,
)
# "Can you tell X apart from Y", "can you tell whether", "can you distinguish" ask what the user
# knows; the reply is the answer. Only the ask is blanked. "Can you tell me when it appears" and
# "can you tell the host to rehost" stay asks.
KNOWLEDGE_QUESTION_RE = re.compile(
    r"\b(?:can|could)\s+you\s+(?:(?:\w+ly|still|even|ever|always|already)\s+)?"
    r"(?:tell\s+(?!me\b|us\b)(?=(?:(?!\bto\b)[^.!?])*?\b(?:apart|from)\b)"
    r"|tell\s+(?:whether|if|which|the\s+difference)\b"
    r"|(?:distinguish|differentiate|discern)\b(?!\s+(?:me|us)\b))",
    re.IGNORECASE,
)
FIRST_PERSON_OR_INSTRUMENT_RE = re.compile(
    r"\b(?:i|i'll|i'm|i'd|i've|me|my|we|we'll|we're|us|our|probe|log|logs|scan|trace|tracer"
    r"|monitor|watcher|hook|oracle|frida|telemetry)\b",
    re.IGNORECASE,
)

# "I need its numbers" on a line naming a running task is awaited from that task, whose finished
# notification wakes the agent. Blanked only for its/their, on such a line, with no second person
# in the sentence; "I need the game open" stays an ask.
TASK_OUTPUT_NEED_RE = re.compile(
    r"\b(?:what\s+)?i(?:'d|\s+would|\s+still)?\s+need(?:\s+(?:is|are))?\s+(?:its|their)\b",
    re.IGNORECASE,
)
SECOND_PERSON_RE = re.compile(r"\b(?:you|your|yours|yourself|yourselves)\b", re.IGNORECASE)


def sentences(text):
    """(sentence, whether its line names a running background task) for each sentence."""
    for line in text.split("\n"):
        on_task_line = RUNNING_ID_RE is not None and RUNNING_ID_RE.search(line) is not None
        for sentence in re.split(r"(?<=[.!?])\s+", line):
            yield sentence, on_task_line


# --- asks for a change the agent can read on GitHub (see the header) -------------------------------
# The user's act, within the asking clause: from the ask phrase to the next clause boundary, so
# "Once you mark them ready" is judged and the agent's own "I'll merge them" after the comma is not.
EXTERNAL_ACTION_RE = re.compile(
    r"\bmark\w*\s+(?:[\w#-]+\s+){0,5}?(?:as\s+)?ready\b|\bundraft\w*|\bready\s+for\s+review\b"
    r"|\bapprov\w*|\bmerg(?:e|es|ed|ing)\b|\bclos(?:e|es|ed|ing)\b|\breopen\w*"
    r"|\bre-?run\w*|\bre-?trigger\w*|\btrigger\w*|\bdispatch\w*|\bkick\w*\s+off\b"
    r"|\benabl\w*|\bdisabl\w*|\btoggl\w*|\bturn\w*\s+(?:on|off)\b"
    r"|\bchang\w*\s+(?:[\w-]+\s+){0,3}?settings?\b"
    r"|\breview(?:s|ed|ing)?\b|\blabel\w*|\bassign\w*"
    r"|\bstart\w*\s+(?:[\w-]+\s+){0,3}?(?:run|workflow|ci|job)s?\b",
    re.IGNORECASE,
)
# What the act is done to. In the clause itself, or, when the clause names it by a pronoun
# ("mark them ready"), in the asking sentence or the one before it.
EXTERNAL_OBJECT_RE = re.compile(
    r"(?<![\w&])#\d+\b|\bPRs?\b|\bpull\s+requests?\b|\bdrafts?\b|\bgithub\b|\bCI\b"
    r"|\bworkflows?\b|\bbranch\s+protection\b|\brepo(?:sitory)?\b|\bchecks?\s+runs?\b",
    re.IGNORECASE,
)
# Acts that only ever name GitHub state.
EXTERNAL_INHERENT_RE = re.compile(r"\bundraft\w*|\bready\s+for\s+review\b", re.IGNORECASE)
PRONOUN_RE = re.compile(r"\b(?:it|them|both|they|these|those|each|all)\b", re.IGNORECASE)
PR_NUMBER_RE = re.compile(
    r"(?<![\w&])#(\d+)\b|\bPRs?\s*#?(\d+)\b|\bpull(?:s|\s+request)?\s*[/#]?\s*(\d+)\b",
    re.IGNORECASE,
)


def ask_clause(s):
    m = ASK_RE.search(s)
    if not m:
        return ""
    end = re.search(r"[,;:.!?–—]", s[m.end():])
    return s[m.start(): m.end() + end.start()] if end else s[m.start():]


def external_ask(s, context):
    """Whether the ask in `s` is for a GitHub change, judged with `context` (this sentence and the
    one before it, scrubbed)."""
    clause = ask_clause(s)
    if not clause or not EXTERNAL_ACTION_RE.search(clause):
        return False
    if EXTERNAL_INHERENT_RE.search(clause) or EXTERNAL_OBJECT_RE.search(clause):
        return True
    return bool(PRONOUN_RE.search(clause) and EXTERNAL_OBJECT_RE.search(context))


offending = None
external = False
named_prs = set()
previous = ""
for sentence, on_task_line in sentences(TABLE_ROW_RE.sub(" ", scrub(closing))):
    s = KNOWLEDGE_QUESTION_RE.sub(" ", RULE_CONDITIONAL_RE.sub(" ", sentence))
    s = TYPED_REPLY_ASK_RE.sub(" ", s).strip()
    if HANDS_REPLY_PHRASE and REPLY_NOUN_RE.search(previous + " " + sentence):
        s = REPLY_PRONOUN_NEED_RE.sub(" ", s).strip()
    context = previous + " " + sentence
    if sentence.strip():
        previous = sentence
    if not FIRST_PERSON_OR_INSTRUMENT_RE.search(s):
        s = GENERIC_YOU_RE.sub(" ", s).strip()
        s = GAME_MECHANIC_YOU_RE.sub(" ", s).strip()
    if on_task_line and not SECOND_PERSON_RE.search(sentence):
        s = TASK_OUTPUT_NEED_RE.sub(" ", s).strip()
    if not s or not ASK_RE.search(s):
        continue
    is_external = external_ask(s, context)
    # An approval of a PR on GitHub is a change the agent can read, not a typed approval: the act's
    # own words do not exempt it, while any other exempt phrase in the sentence still does.
    if EXEMPT_RE.search(EXTERNAL_ACTION_RE.sub(" ", s) if is_external else s):
        continue
    offending = s
    external = is_external
    if external:
        named_prs = {next(g for g in m.groups() if g) for m in PR_NUMBER_RE.finditer(context)}
        # A PR the context names as already merged or closed is not the one the ask is about
        # (cupcake_ready_ask_link.settled_numbers). 2026-12-04: "<one PR> (the DllMain SteamAPI fix)
        # is already merged into main. The other seven are drafts waiting for you to mark them
        # ready." demanded a poll of the merged one.
        try:
            import cupcake_ready_ask_link as _ready_link
            named_prs -= _ready_link.settled_numbers(context)
        except Exception:
            pass
    break

# --- the receiver ------------------------------------------------------------------------------

WAIT_CMD_RE = re.compile(
    r"\buntil\b|\bwhile\b[^\n]*\bdo\b|\binotifywait\b"
    r"|\bgrep\s+(?:-[A-Za-z]*m\s*\d|--max-count)"
    r"|\btail\b[^|\n]*\s-[A-Za-z]*[fF]\b[^\n]*\|\s*(?:head\b|sed\s+[^|\n]*\bq\b|awk\b[^\n]*\bexit\b)",
)
# A command that reads GitHub state. Split at shell separators first, so the PR number has to sit in
# the same `gh` call: "gh pr view 642 ..." names it, "sleep 6" beside an unrelated call does not.
POLL_CMD_RE = re.compile(
    r"\bgh\s+(?:pr|run|api|workflow|repo|issue|release)\b|\bapi\.github\.com\b", re.IGNORECASE
)
SHELL_SPLIT_RE = re.compile(r"[;&|\n`]|\$\(|\)")


# A `for <var> in <list>` loop names the PRs of its list in every call that reads `$<var>`
# (2026-12-04: `until for n in 693 694 ...; do [ "$(gh pr view $n --repo ... --json isDraft ...)" =
# false ] && ... done; false; do sleep 60; done` polls seven PRs, and was not seen to poll any).
FOR_LIST_RE = re.compile(r"\bfor\s+([A-Za-z_]\w*)\s+in\s+([^;\n]*?)\s*(?:;|\n|\bdo\b)")
NUMBER_TOKEN_RE = re.compile(r"(?<![\w.-])(\d+)(?![\w.-])")


def _loop_lists(cmd):
    lists = {}
    for m in FOR_LIST_RE.finditer(cmd or ""):
        lists.setdefault(m.group(1), set()).update(NUMBER_TOKEN_RE.findall(m.group(2)))
    return lists


def polls_named_state(cmd, prs):
    calls = [c for c in SHELL_SPLIT_RE.split(cmd or "") if POLL_CMD_RE.search(c)]
    if not calls:
        return False
    if not prs:
        return True
    lists = _loop_lists(cmd)
    for c in calls:
        polled = set(NUMBER_TOKEN_RE.findall(c))
        for var, numbers in lists.items():
            if re.search(r"\$(?:\{" + re.escape(var) + r"\}|" + re.escape(var) + r"(?!\w))", c):
                polled |= numbers
        if polled & set(prs):
            return True
    return False


# A Bash a hook refused, one that finished and one whose finished notification came in any carrier
# (a user event, a mid-turn queued_command attachment, a queue-operation) are all gone from this list.
_receivers = [t for t in scan.running_background_tasks(events)
              if t.kind == "monitor" or WAIT_CMD_RE.search(t.command or "")]


def received(is_external, prs):
    if not is_external:
        return bool(_receivers)
    # A Monitor counts only when its command polls GitHub for the PR: a Monitor on a split's status
    # file hears the split's command end, not the change, which the user can make elsewhere.
    return any(polls_named_state(t.command, prs) for t in _receivers)


if offending is not None and not received(external, named_prs):
    sys.stdout.write("ASKNORECEIVER:" + ("EXTERNAL:" if external else "") + offending[:300])
    sys.exit(0)

# --- a hand-over split that changes GitHub is an ask, whatever the prose says ------------------------
# 2026-12-02: the closer said "A split with the ready, CI-watch and merge commands is open for you,
# and monitor bn1jd6ugq is watching it." No ask phrase matched, and the only receiver was a Monitor
# on the split's status file. A split still open whose `gh pr ready|merge|close|reopen` has not run
# to its end (no `exit=` in its status file) asks the user for that change, so it needs a live wait
# that polls each PR it names.
try:
    import cupcake_ready_ask_link as ready_link
    _splits = ready_link.github_change_splits(events)
except Exception:
    _splits = []
for split in _splits:
    if not split.open or split.finished():
        continue
    if received(True, set(split.numbers)):
        continue
    acts =", ".join(sorted({f"gh pr {v}" for v in split.verbs})) + " " + ", ".join(
        f"#{n}" for n in split.numbers)
    sys.stdout.write(
        "ASKNORECEIVER:EXTERNAL:" + (
            f"kitty split {split.window_id} ({split.title}) hands you {acts}, still open and not run "
            "to its end; a Monitor on its status file hears the split end, not the change on GitHub"
        )[:300])
    sys.exit(0)
PY
