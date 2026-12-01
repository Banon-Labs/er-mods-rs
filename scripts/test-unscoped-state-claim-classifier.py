#!/usr/bin/env python3
"""Regression for the unscoped-universal-state-claim detector, both directions.

The subject is `scripts/cupcake_unscoped_state_claim.py`, the module
`.cupcake/signals/last_assistant_unscoped_state_claim.sh` imports -- so what is asserted here is the
code that runs in production, not a copy of it. (The wall-of-text classifier test carries the same
note for the same reason: a test with its own copy of the classifier can pass while production
counts differently.)

Most of this file is the negative side, deliberately. A guard that cries wolf gets ignored, and this
one lives on the Stop event where a false halt costs the user a rewrite of a correct answer. The
false-positive rate is not a hope here: the shipped detector was measured against 438 closing prose
blocks from six real session transcripts, and the shapes that made the first draft halt 5.7% of them
are pinned below one by one, next to the true positives they must not take with them.

The HALT'S demand is RESCOPING, not citation. That is why `THE_INCIDENT` (which already contained
"395 of 417" and "zero REFUSED lines") must fire while `THE_REPAIR` ("no address-translation refusal
was logged") must not. A test suite that let both fire, or neither, would describe a different rule.
"""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from cupcake_unscoped_state_claim import offending_clause  # noqa: E402  (path set above)

# The verbatim closing prose from 2026-09-06. Frozen: this exact paragraph must halt, and the clause
# quoted back must be the OVERREACH, not the evidence sitting beside it in the same sentence.
THE_INCIDENT = (
    "Measured, and for this bug the answer is no: **395 of 417** addresses have a verified 1.17 "
    "row, and both of the last two runs contain **zero** REFUSED lines -- nothing on the "
    "boot/title/load path is silently switched off, so dead features are not what is hiding this "
    "bug."
)

# What the same turn should have said instead.
THE_REPAIR = (
    "No address-translation refusal was logged in either run. That covers only address translation: "
    "a gate compiled in and hard-disabled emits nothing, so this evidence says nothing about the "
    "twelve `false` gates on the title path."
)

# (name, text, must_fire)
CASES: list[tuple[str, str, bool]] = [
    # ---- The defect ----------------------------------------------------------------------------
    ("the-incident-verbatim", THE_INCIDENT, True),
    ("nothing-is-disabled", "Nothing in the boot path is disabled.", True),
    ("everything-is-working", "Everything on the title path is working.", True),
    ("none-of-the-gates-are-dead", "None of the gates are dead.", True),
    ("not-one-hook-is-broken", "Not one hook is broken.", True),
    ("every-gate-is-active", "Every gate on that path is active.", True),
    ("all-the-hooks-are-installed-off", "All of the hooks are off.", True),
    ("no-noun-is-state", "No compiled-in feature is switched off.", True),
    # "no X <verb>s" -- the quantifier reaching a finite verb instead of a copula.
    ("no-feature-affects", "No compiled-in feature affects the Continue flow.", True),
    ("nothing-causes", "Nothing in that path causes the freeze.", True),
    # Real closing prose from the transcript audit. Both are the incident's shape with different
    # words, and both were correctly flagged when the shipped detector was measured.
    ("nothing-is-wrong-with", "Nothing is wrong with the first load.", True),
    ("nothing-about-the-save", "Nothing about the save is broken.", True),
    # The adverb the incident actually used. "silently <anything>" is a state predicate on its own,
    # because the whole point of the word is to assert an absence of evidence.
    ("silently-skipped", "Nothing on that path is silently skipped.", True),
    # `never` survives as an adverb inside another quantifier's clause even though it is not itself
    # a quantifier any more -- the overreach is carried by `nothing`, and it still fires.
    ("nothing-is-never-off", "Nothing on the boot path is never switched off.", True),

    # ---- Escape 1: A first-person confession of absence ----------------------------------------
    # Admitting a thing does not exist is the behaviour being asked for. Punishing it would teach
    # exactly the overclaiming this guard exists to stop.
    ("confession-have-not-built", "I have not built it.", False),
    ("confession-nothing-was-created", "Nothing was created in this turn.", False),
    ("confession-did-not-write", "I did not write the gate.", False),
    ("confession-nothing-exists", "No such gate exists, and I have not written one.", False),
    ("confession-cannot-measure", "I cannot measure that, so nothing about it is proven.", False),

    # ---- Escape 2: A measured run outcome ------------------------------------------------------
    # A bounded observation carrying its own subject is the repair, not the defect.
    ("run-zero-characters-loaded", "Zero characters loaded in that run.", False),
    ("run-no-pr-exists", "No PR exists for this branch.", False),
    ("run-produced-no-refused", "The run produced no REFUSED lines.", False),
    ("run-zero-cpu-ticks", "The probe recorded 0 CPU ticks.", False),
    ("run-no-crashes-observed", "No crashes were observed across the two runs.", False),

    # ---- Escape 3: A named mechanism -----------------------------------------------------------
    # The quantifier bound to a concrete named signal/log token is the rescoped sentence the halt
    # demands, so it must pass -- otherwise the guard punishes its own required fix.
    ("named-the-repair", THE_REPAIR, False),
    ("named-refusal-logged", "No address-translation refusal was logged.", False),
    ("named-refused-line", "No REFUSED line appeared in either run.", False),
    ("named-oracle", "No oracle_player_present semaphore is missing from the run.", False),

    # ---- Quoted / structured text --------------------------------------------------------------
    # Quoting this policy, its incident, or its test fixture must never trip it.
    (
        "quoted-double",
        'The guard fires on "nothing on the boot path is switched off" when only one mechanism was '
        "measured.",
        False,
    ),
    (
        "quoted-backtick",
        "The guard fires on `nothing is switched off` when only one mechanism was measured.",
        False,
    ),
    (
        "quoted-fenced",
        "Here is the banned shape:\n\n```\nnothing on the boot path is switched off\n```",
        False,
    ),
    ("structure-list-item", "Findings:\n- nothing on the boot path is switched off", False),
    (
        "structure-table-row",
        "| claim | verdict |\n|---|---|\n| nothing is switched off | wrong |",
        False,
    ),
    ("structure-heading", "## nothing is switched off\n\nThe census is below.", False),

    # ---- The measured false positives of the first draft ---------------------------------------
    # Every one of these is real closing prose from a session transcript that the first draft halted
    # and the shipped detector does not. They are the difference between 5.7% and 0.7%.
    ("fp-never-hands-off", "The title never hands off.", False),
    ("fp-never-involved", "The ending-request evaluator was never involved.", False),
    ("fp-never-fires", "On your path that early-out may never fire at all.", False),
    ("fp-nothing-is-running", "Nothing is running.", False),
    ("fp-everything-is-running", "The owner is alive and everything is running.", False),
    ("fp-none-of-that", "None of that causes the black screen.", False),
    ("fp-all-seven-gates", "The commit clears all seven gates it fails on.", False),
    (
        "fp-cross-clause-comma",
        "A 36-point mouse sweep moves nothing, injection is inert because the menu reads a "
        "different field.",
        False,
    ),
    (
        "fp-no-destination-block",
        "Firing it after the MoveMap completed started a second load with no destination block.",
        False,
    ),
    # "nothing else" / "no other" range over what is left of a set the text just listed. The first is
    # verbatim from fixture ask_need_it_authorize_reply.jsonl, which halted on it (2026-11-29).
    (
        "fp-nothing-else-fails",
        "On both PRs, every red job (lint, cargo-build, and the report job that summarises them) is "
        "a cargo fmt diff. Nothing else fails.",
        False,
    ),
    ("fp-no-other-gate-is-off", "No other gate is switched off.", False),
    ("fp-none-of-the-others", "None of the others is broken.", False),
    # The complement escape is for negatives only; a positive universal over the rest still fires.
    ("everything-else-is-working", "Everything else on the title path is working.", True),
    # "no longer" is not a quantifier; reading it as one contradicts the rescoping the guard asks for.
    ("fp-no-longer-disabled", "That gate is no longer disabled.", False),
    # This repo's own guard prose, which a generic "<verb>ing" predicate would have halted.
    ("fp-promise-nothing-will-keep", "This halts a promise nothing is going to keep.", False),

    # ---- Ordinary prose ------------------------------------------------------------------------
    ("plain-report", "The offset is 0x40 and the branch is pushed.", False),
    ("empty", "", False),
    ("whitespace", "   \n\n  ", False),
]


def main() -> int:
    bad = 0
    for name, text, must_fire in CASES:
        hit = offending_clause(text)
        ok = bool(hit) == must_fire
        bad += 0 if ok else 1
        verdict = "fire  " if must_fire else "silent"
        detail = f" -> {hit!r}" if hit else ""
        print(f"  {'ok  ' if ok else 'FAIL'} [{verdict}] {name}{detail}")

    # The clause quoted back must be the OVERREACH, not the evidence beside it in the same sentence.
    # This is the whole reason the detector splits clauses instead of sentences: a sentence-level
    # scan would have found "REFUSED" sitting right there and escaped on it.
    quoted = offending_clause(THE_INCIDENT)
    if quoted != "nothing on the boot/title/load path is silently switched off":
        print(f"  FAIL [quote] the incident must be quoted back by its overreaching clause, got {quoted!r}")
        bad += 1
    else:
        print("  ok   [quote] the incident is quoted back by its overreaching clause, not its evidence")

    if bad:
        print(f"unscoped-state-claim classifier: {bad} FAILED", file=sys.stderr)
        return 1
    print(f"unscoped-state-claim classifier: all {len(CASES) + 1} cases passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
