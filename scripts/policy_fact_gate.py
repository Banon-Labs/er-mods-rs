#!/usr/bin/env python3
"""The shared half of the source-fact policy gates: the env-gate and marker-gate twins.

`scripts/check-env-gate-comments.py` and `scripts/check-marker-file-gates.py` police two shapes of
feature gate in the DLL source (an `std::env::var("ER_QUICKLOAD_...")` read, and a
`.join("er-quickload-*.txt").exists()` toggle) under one policy: every gate fails unless it is a
justified entry in its baseline's `diagnostic_gates`, the baseline's deprecated allowlists stay
empty, and the declarative `.rego` beside it still carries its required snippets as real Rego logic.
Everything except "what is a gate in this source text" was the same code in both files, kept
identical by a comment asking whoever touched one copy to touch the other. It lives here instead.
`scripts/check-reload-trace-policy.py` shares the selftest scaffolding (`Checks`, the two broken
blankers).

Each gate keeps its own entry point, filename and module-level paths (`REPO_ROOT`, `BASELINE_PATH`,
`POLICY_PATH`), and passes them in at call time, so the fixture tests that repoint those globals
(`scripts/test-env-gate-comments.py`, `scripts/test-marker-file-gates.py`) still steer every call.

`--selftest` checks each helper here against frozen inputs.
"""
from __future__ import annotations

import json
import os
import re
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
try:  # noqa: E402 - repo-local; the sys.path line above is what makes it work
    from repo_source_scan import rust_code_only as code_only
except ImportError as missing:  # a shared reader that cannot load must stop the gate, not degrade
    raise ImportError(
        "scripts/repo_source_scan.py could not be imported, so comments and string bodies cannot be "
        "blanked before matching. Without it the policy gates read PROSE as code. Fix the import "
        "rather than restoring a local copy."
    ) from missing


@dataclass(frozen=True)
class Finding:
    path: Path
    line: int
    rule: str
    source: str
    guidance: str

    def to_json(self) -> dict[str, object]:
        return {
            "path": str(self.path),
            "line": self.line,
            "rule": self.rule,
            "source": self.source,
            "guidance": self.guidance,
        }


def relative(path: Path, repo_root: Path) -> Path:
    try:
        return path.relative_to(repo_root)
    except ValueError:
        return path


def match_is_code(source_text: str, code_text: str, match: re.Match) -> bool:
    """True when the match's call prefix survived blanking -- i.e. it is code, not prose.

    `code_only` blanks string bodies as well as comments, and both gates' payload lives inside a
    string literal (`std::env::var("ER_QUICKLOAD_X")`, `.join("er-quickload-x.txt")`), so the regex
    cannot simply be run over the blanked text -- it would match nothing at all, anywhere, and the
    gate would go permanently and silently green. Offsets are preserved by `code_only` and the
    quote characters themselves are never blanked, so the span from the match start up to and
    including the opening quote is a faithful oracle: all spaces inside a comment, all spaces inside
    an enclosing string literal, byte-identical in real code.

    PRECONDITION: group 1 of `match` is the string body and begins one character after its opening
    quote -- true of `ENV_READ_RE` in `check-env-gate-comments.py` and of `MARKER_JOIN_RE` in
    `check-marker-file-gates.py`.
    """
    span = slice(match.start(), match.start(1))
    return code_text[span] == source_text[span]


def rego_code_only(text: str) -> str:
    """`text` as Rego code ONLY: string bodies and `#` comments blanked, offsets preserved.

    Not a second stripper -- the hard half (which quotes open a string, which do not) is delegated
    to the shared `code_only`, and this adds exactly one Rego-dialect rule on top: `#` runs to end
    of line. Order matters and is the whole safety argument: `code_only` runs first, so a `#` that
    lives inside a string body has already become a space and cannot amputate the rest of a real
    rule line. Applied per line because a Rego string literal cannot span a newline; a backtick raw
    string can, and is the one shape this does not model (neither policy file uses one).
    """
    out = []
    for line in text.split("\n"):
        blanked = code_only(line)
        hash_at = blanked.find("#")
        out.append(blanked if hash_at < 0 else blanked[:hash_at] + " " * (len(blanked) - hash_at))
    return "\n".join(out)


def policy_facts_from_text(policy_text: str, structural: tuple[str, ...], documentary: tuple[str, ...],
                           blank=rego_code_only) -> dict[str, object]:
    """Which required policy snippets are missing, split by how each is allowed to be satisfied.

    A structural snippet must be real Rego logic, so it is looked for in the text with comments and
    string bodies blanked: a requirement a comment can satisfy is not a requirement. A documentary
    snippet is prose by design and is looked for in the raw text."""
    code_text = blank(policy_text)
    return {
        "missing_structural": [snippet for snippet in structural if snippet not in code_text],
        "missing_documentary": [snippet for snippet in documentary if snippet not in policy_text],
    }


def load_baseline_data(baseline_path: Path) -> dict:
    if not baseline_path.exists():
        return {}
    return json.loads(baseline_path.read_text(encoding="utf-8"))


def load_diagnostic_gates(data: dict) -> dict[str, str]:
    """Map of gate key -> rationale for sanctioned diagnostic-only gates."""
    raw = data.get("diagnostic_gates", {})
    if not isinstance(raw, dict):
        return {}
    return {str(k): str(v) for k, v in raw.items()}


def policy_findings(policy_path: Path, structural: tuple[str, ...], documentary: tuple[str, ...], *,
                    repo_root: Path, missing_rule: str, missing_guidance: str, drift_rule: str,
                    drift_guidance: str) -> list[Finding]:
    """One finding when the policy file is gone, one when it lacks a required snippet, else none."""
    if not policy_path.exists():
        return [Finding(relative(policy_path, repo_root), 0, missing_rule, "<missing>", missing_guidance)]
    facts = policy_facts_from_text(policy_path.read_text(encoding="utf-8", errors="replace"),
                                   structural, documentary)
    missing_structural = list(facts["missing_structural"])  # type: ignore[arg-type]
    missing_documentary = list(facts["missing_documentary"])  # type: ignore[arg-type]
    if not (missing_structural or missing_documentary):
        return []
    parts = []
    if missing_structural:
        parts.append("structural (must be real Rego logic, not a comment or a deny message): "
                     + ", ".join(missing_structural))
    if missing_documentary:
        parts.append("documentary: " + ", ".join(missing_documentary))
    return [Finding(relative(policy_path, repo_root), 0, drift_rule, "; ".join(parts), drift_guidance)]


def deprecation_findings(data: dict, keys: tuple[str, ...], baseline_path: Path, *, repo_root: Path,
                         rule: str, guidance: str) -> list[Finding]:
    """A finding for each deprecated allowlist that was re-populated. `{key}` in `guidance` is the
    allowlist's name."""
    findings: list[Finding] = []
    for key in keys:
        value = data.get(key)
        if value:
            findings.append(
                Finding(
                    relative(baseline_path, repo_root),
                    0,
                    rule,
                    f'"{key}" has {len(value)} entr{"y" if len(value) == 1 else "ies"}',
                    guidance.replace("{key}", key),
                )
            )
    return findings


def blank_nothing(text: str) -> str:
    """A gate's behaviour before it blanked anything -- comments and strings are not stripped.

    Frozen and named for what it is, not composed from `code_only`: a selftest's stand-in for "the
    blanker never ran", used to show that a prose control would have been misread as code by the
    old gate. Never used outside a selftest.
    """
    return text


def blank_everything(text: str) -> str:
    """A `blank` that sees nothing -- every character replaced with a space, offsets preserved.

    A selftest's stand-in for a blanker broken in the other direction: over-blanking, the failure
    `scripts/audit-1170-gate-bypass.py` shipped with (its private char-literal-blind stripper erased
    live code in 42 files). Used only to prove a positive control is capable of failing.
    """
    return " " * len(text)


class Checks:
    """A selftest's failure list: `check(name, condition)` records a failure, `report()` prints
    every failure and the count, and returns the exit code."""

    def __init__(self) -> None:
        self.failures: list[str] = []

    def check(self, name: str, condition: object) -> None:
        if not condition:
            self.failures.append(name)

    def report(self) -> int:
        for line in self.failures:
            print(f"selftest FAIL {line}")
        print(f"selftest: {len(self.failures)} failure(s)")
        return 1 if self.failures else 0


def selftest() -> int:
    import contextlib
    import io

    checks = Checks()
    check = checks.check
    root = Path("/repo")

    check("relative strips the repo root", relative(root / "a" / "b.rs", root) == Path("a/b.rs"))
    check("relative keeps a path outside the repo", relative(Path("/elsewhere/x"), root) == Path("/elsewhere/x"))

    pattern = re.compile(r'std::env::var\(\s*"(ER_QUICKLOAD_[A-Z_]*)"')
    real = 'let x = std::env::var("ER_QUICKLOAD_X");'
    prose = '// std::env::var("ER_QUICKLOAD_X")'
    check("match_is_code: a real read is code", match_is_code(real, code_only(real), pattern.search(real)))
    check("match_is_code: a commented read is prose", not match_is_code(prose, code_only(prose), pattern.search(prose)))
    check("match_is_code: the raw text against itself always matches",
          match_is_code(prose, blank_nothing(prose), pattern.search(prose)))

    rego = 'allow if { input.tag == "#"; input.ok }  # trailing comment\n# whole-line comment\nx := 1'
    blanked = rego_code_only(rego)
    check("rego_code_only preserves length", len(blanked) == len(rego))
    check("rego_code_only keeps the rule after a # inside a string", "input.ok" in blanked)
    check("rego_code_only blanks a trailing comment", "trailing" not in blanked and "whole-line" not in blanked)
    check("rego_code_only keeps later lines", blanked.endswith("x := 1"))

    facts = policy_facts_from_text('# allow if\ndeny if { "doc" }', ("allow if", "deny if"), ("doc", "absent"))
    check("policy_facts: a snippet only in a comment is missing",
          facts == {"missing_structural": ["allow if"], "missing_documentary": ["absent"]})
    facts = policy_facts_from_text("# allow if\n", ("allow if",), (), blank=blank_nothing)
    check("policy_facts: the blank parameter is used", facts["missing_structural"] == [])

    check("blank_nothing is the identity", blank_nothing("a // b") == "a // b")
    check("blank_everything keeps the length and nothing else", blank_everything("ab\nc") == "    ")
    check("load_diagnostic_gates: not a dict", load_diagnostic_gates({"diagnostic_gates": ["x"]}) == {})
    check("load_diagnostic_gates: coerces to str", load_diagnostic_gates({"diagnostic_gates": {1: 2}}) == {"1": "2"})
    check("load_diagnostic_gates: absent", load_diagnostic_gates({}) == {})

    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        check("load_baseline_data: a missing file is empty", load_baseline_data(base / "none.json") == {})
        (base / "b.json").write_text('{"k": [1]}', encoding="utf-8")
        check("load_baseline_data: reads JSON", load_baseline_data(base / "b.json") == {"k": [1]})

        kw = dict(repo_root=base, missing_rule="gone", missing_guidance="restore it", drift_rule="drift",
                  drift_guidance="put it back")
        gone = policy_findings(base / "p.rego", ("allow if",), ("doc",), **kw)
        check("policy_findings: a missing policy is one finding",
              gone == [Finding(Path("p.rego"), 0, "gone", "<missing>", "restore it")])
        (base / "p.rego").write_text("# allow if\n", encoding="utf-8")
        drift = policy_findings(base / "p.rego", ("allow if",), ("doc",), **kw)
        check("policy_findings: drift names both classes",
              drift == [Finding(Path("p.rego"), 0, "drift",
                                "structural (must be real Rego logic, not a comment or a deny message): allow if; "
                                "documentary: doc", "put it back")])
        (base / "p.rego").write_text("allow if { true }\n# doc\n", encoding="utf-8")
        check("policy_findings: a clean policy has none", policy_findings(base / "p.rego", ("allow if",), ("doc",), **kw) == [])

        dep = deprecation_findings({"a": [1], "b": [1, 2], "c": []}, ("a", "b", "c"), base / "b.json",
                                   repo_root=base, rule="dep", guidance="`{key}` must stay empty")
        check("deprecation_findings: one per populated key, singular and plural",
              [(f.source, f.guidance) for f in dep]
              == [('"a" has 1 entry', "`a` must stay empty"), ('"b" has 2 entries', "`b` must stay empty")])
        check("deprecation_findings: path is repo-relative", dep and dep[0].path == Path("b.json"))

    check("Finding.to_json", Finding(Path("x"), 3, "r", "s", "g").to_json()
          == {"path": "x", "line": 3, "rule": "r", "source": "s", "guidance": "g"})

    inner = Checks()
    inner.check("passes", True)
    inner.check("fails", False)
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        code = inner.report()
    check("Checks.report prints each failure and the count, and exits 1",
          code == 1 and out.getvalue() == "selftest FAIL fails\nselftest: 1 failure(s)\n")

    return checks.report()


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        raise SystemExit(selftest())
    print(__doc__)
    raise SystemExit(2)
