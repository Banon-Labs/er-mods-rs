#!/usr/bin/env python3
"""Refuse game addresses written as absolute VAs at a fixed image base in shipped Rust code.

Why
===
The user's words: "we can't use VAs, we have to use RVAs because not everyone has a base of
0x1_4000_0000". `eldenring.exe` prefers 0x1_4000_0000 and Seamless Co-op's `ersc.dll` prefers
0x1_8000_0000, but nothing obliges a loader to honour a preferred base. Code that runs in the game
reaches a game address as `module base + RVA`, with the base read from the running process.

The incident: `crates/er-quickload/src/constants/gaitem_restore.rs` held
`MENUJOB_IFELSE_VTABLE_VA: usize = 0x142aa7ac8` and
`MENUJOB_LOADGAME_VTABLE_VA = 0x1_4000_0000 + ...Rva`, and no gate refused either.
`audit-ungated-game-addresses.py` asks a different question (does a `base + RVA` pass a build
gate before it is used) and let the second one in through a baseline row.

What it refuses
===============
In code that ships in a DLL, any integer literal whose value lies inside one of the two images
at its preferred base (`IMAGES` below): a raw VA (`0x142aa7ac8`), the base itself in a sum
(`0x1_4000_0000 + X_RVA`), a decimal spelling, any suffix. Plus every use, in shipped code, of a
name a build-shared file binds to such a value (`GAME_IMAGE_BASE` in a `getter_sites.rs` that
both `build.rs` and `src/` include).

What it allows, and why
=======================
* Build scripts. `build.rs`, everything under `build-support/`, and files only a build script
  `include!`s read the game image file on disk, where the PE's preferred base is the only base
  there is (`build-support/prologue_build.rs`, `Image::base` and `bytes_at`). They never run in
  the game process.
* A file both a build script and `src/` include (`getter_sites.rs`, `patch_sites.rs`): its
  `const NAME = <VA or base>;` declarations are the build half's input and are allowed; the gate
  then follows each such name into shipped code instead.
* Tests. `#[cfg(test)]` items, `#[test]` functions, modules declared under `#[cfg(test)]` (the
  `tests.rs` files), files only such code includes, and a crate's `tests/`, `benches/` and
  `examples/`. None of it is in a shipped DLL; it uses the preferred base as a fixture module base
  and to check that an RVA is the Ghidra VA minus the base, which is the conversion this gate asks
  for.
* Comments, doc comments and string bodies, log text included. A Ghidra VA there is a pointer
  into the RE notes, which are written against the preferred base; the program never computes
  with it. A log line that prints a VA it computed (`format!("{:x}", BASE + rva)`) is still code
  and still refused.
* Values outside both images (a heap pointer such as 0x1_8e31_9ea0 in a test, a hash): the
  image ranges are the measured `SizeOfImage` rounded up, not every number above 0x1_4000_0000.

How a file is classified
========================
The module graph is followed rather than guessed from names: `mod NAME;` (with `#[path]`) and
`include!` (a relative path or `concat!(env!("CARGO_MANIFEST_DIR"), "/x")`) carry the includer's
context, or `test` when the declaration sits in a test region. A file is shipped when any shipped
file reaches it, and a file nothing reaches is treated as shipped, so a resolution this scanner
gets wrong errs toward refusing.
"""

from __future__ import annotations

import argparse
import re
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from repo_source_scan import rust_code_only, rust_source_files  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[1]

# (name, preferred base, upper bound). Measured from the PE optional headers of the supported
# builds: eldenring.exe 2.7.2.0 ImageBase 0x140000000 SizeOfImage 0x5dfd600; ersc.dll v2.0.3
# ImageBase 0x180000000 SizeOfImage 0xd67000. Rounded up (to 128 MiB and 32 MiB) so a later build
# that grows a little is still covered.
IMAGES = (
    ("eldenring.exe", 0x1_4000_0000, 0x1_4800_0000),
    ("ersc.dll", 0x1_8000_0000, 0x1_8200_0000),
)

# Only literals long enough to reach 0x1_4000_0000 (hex with a leading 1 and 8 more digits, or
# 10 decimal digits): every other integer is below both images, and matching them all made this
# regex the slowest step of the scan.
INT_LITERAL = re.compile(
    r"(?<![\w.])(0x1[0-9A-Fa-f_]{8,}|[1-9][0-9_]{9,})"
    r"(?:_?(?:u64|u128|usize|i64|i128|isize))?(?![\w.])"
)
# A cheap superset of INT_LITERAL hits that land in an image, to pick which files are worth
# lexing: hex 0x1_4.../0x1_8..., decimal 53..-55.. (eldenring.exe) and 64.. (ersc.dll). Two
# patterns, not one alternation: the alternation took 0.44 s over the tree, the pair 0.11 s.
RAW_PREFILTERS = (
    re.compile(r"0x1_?[48][0-9A-Fa-f_]{7}"),
    re.compile(r"[56]_?[345][0-9_]{8}"),
)
MOD_INDEX = re.compile(r"mod (\w+);")
RS_STRING_END = re.compile(r'\.rs"')
STRING_LITERAL = re.compile(r'"(?:\\.|[^"\\])*"')


def needs_lexing(raw: str) -> bool:
    """Whether a prefilter hit in `raw` could be code. 299 of the 1,033 files hold a Ghidra VA,
    nearly all of them in `//` comments, and lexing them all is most of the cost; a hit behind a
    `//` that is not inside a string on its own line is a comment and is skipped. Hits inside
    block comments and strings are kept (the lexer then drops them), so this only ever lexes
    more than it must."""
    for prefilter in RAW_PREFILTERS:
        for match in prefilter.finditer(raw):
            line_start = raw.rfind("\n", 0, match.start()) + 1
            before = STRING_LITERAL.sub('""', raw[line_start : match.start()])
            if "//" not in before:
                return True
    return False


ATTR_START = re.compile(r"#!?\[")
# These three start with a literal, not `\b`, so `re` can skip ahead to it (a leading `\b` made
# them 20x slower); `word_start` checks the boundary instead.
MOD_DECL = re.compile(r"mod\s+([A-Za-z_]\w*)\s*;")
PATH_ATTR = re.compile(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]\s*$')
INCLUDE_REL = re.compile(r'include!\s*\(\s*"([^"]+\.rs)"\s*\)')
INCLUDE_MANIFEST = re.compile(
    r'include!\s*\(\s*concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]+\.rs)"\s*\)\s*\)'
)


def word_start(text: str, pos: int) -> bool:
    return pos == 0 or not (text[pos - 1].isalnum() or text[pos - 1] == "_")
CONST_ITEM = re.compile(
    r"\b(?:pub(?:\s*\([^)]*\))?\s+)?(?:const|static)\s+(?:mut\s+)?([A-Z_][A-Z0-9_]*)\s*:[^=;]*=([^;]*);"
)


def image_of(value: int) -> str | None:
    for name, low, high in IMAGES:
        if low <= value < high:
            return name
    return None


def literal_value(text: str) -> int | None:
    digits = text.replace("_", "")
    try:
        return int(digits, 16) if digits[:2].lower() == "0x" else int(digits, 10)
    except ValueError:
        return None


def fixed_base_literals(code: str) -> list[tuple[int, int, str]]:
    """(start, end, image) of every literal in `code` that lands inside an image."""
    hits = []
    for match in INT_LITERAL.finditer(code):
        value = literal_value(match.group(1))
        if value is None:
            continue
        image = image_of(value)
        if image:
            hits.append((match.start(), match.end(), image))
    return hits


def _matching(code: str, open_at: int) -> int:
    """Index just past the bracket closing the one at `open_at` (`[` or `{` or `(`)."""
    pairs = {"[": "]", "{": "}", "(": ")"}
    stack = [pairs[code[open_at]]]
    i = open_at + 1
    while i < len(code) and stack:
        c = code[i]
        if c in pairs:
            stack.append(pairs[c])
        elif stack and c == stack[-1]:
            stack.pop()
        i += 1
    return i


def _test_predicate(attr: str) -> bool:
    """Whether `#[...]` body `attr` makes its item test-only."""
    body = re.sub(r"\s+", "", attr)
    if body in ("test", "tokio::test") or body.endswith("::test"):
        return True
    m = re.fullmatch(r"cfg\((.*)\)", body)
    if not m:
        return False
    pred = m.group(1)
    if pred == "test":
        return True
    m = re.fullmatch(r"all\((.*)\)", pred)
    if m:
        depth, arg, args = 0, "", []
        for c in m.group(1):
            if c == "," and depth == 0:
                args.append(arg)
                arg = ""
                continue
            depth += c == "("
            depth -= c == ")"
            arg += c
        args.append(arg)
        return "test" in args
    return False


def test_regions(code: str) -> list[tuple[int, int]]:
    """Spans of `code` that only a test build compiles."""
    regions = []
    for match in ATTR_START.finditer(code):
        start = match.start()
        close = _matching(code, match.end() - 1)
        body = code[match.end() : close - 1]
        if not _test_predicate(body):
            continue
        if code[start + 1] == "!":  # `#![cfg(test)]`: the whole file
            return [(0, len(code))]
        i = close
        depth = 0
        while i < len(code):
            c = code[i]
            if c in "([" :
                depth += 1
            elif c in ")]":
                depth -= 1
            elif depth == 0 and c == "{":
                i = _matching(code, i)
                break
            elif depth == 0 and c == ";":
                i += 1
                break
            i += 1
        regions.append((start, i))
    return regions


def inside(pos: int, regions: list[tuple[int, int]]) -> bool:
    return any(a <= pos < b for a, b in regions)


@dataclass
class SourceFile:
    path: Path
    crate_root: Path | None
    code: str  # comments and string bodies blanked, offsets kept
    raw: str
    tests: list[tuple[int, int]]
    edges: list[tuple[Path, bool]] = field(default_factory=list)  # (target, declared in a test)


def crate_root_of(path: Path, root: Path) -> Path | None:
    for parent in path.parents:
        if (parent / "Cargo.toml").is_file():
            return parent
        if parent == root:
            break
    return None


def module_dir(path: Path) -> Path:
    if path.name in ("mod.rs", "lib.rs", "main.rs", "build.rs"):
        return path.parent
    return path.parent / path.stem


def declared_edges(
    path: Path, crate_root: Path | None, code: str, raw: str
) -> list[tuple[Path, int]]:
    """(target, offset) of every `mod NAME;` and `include!` in `code` that names an existing file.

    `code` decides where a declaration is (a commented-out one is not); string arguments are read
    from `raw` at the same offsets, since `code` has their bodies blanked."""
    edges = []
    for match in MOD_DECL.finditer(code):
        if not word_start(code, match.start()):
            continue
        name = match.group(1)
        before = raw[max(0, match.start() - 300) : match.start()].rstrip()
        path_attr = PATH_ATTR.search(before)
        if path_attr:
            candidates = [path.parent / path_attr.group(1)]
        else:
            base = module_dir(path)
            candidates = [base / f"{name}.rs", base / name / "mod.rs"]
        for target in candidates:
            if target.is_file():
                edges.append((target.resolve(), match.start()))
                break
    for match in INCLUDE_REL.finditer(raw):
        # `code[start] != "i"`: inside a comment or a string.
        if code[match.start()] != "i" or not word_start(raw, match.start()):
            continue
        target = (path.parent / match.group(1)).resolve()
        if target.is_file():
            edges.append((target, match.start()))
    for match in INCLUDE_MANIFEST.finditer(raw):
        if code[match.start()] != "i" or crate_root is None or not word_start(raw, match.start()):
            continue
        target = (crate_root / match.group(1).lstrip("/")).resolve()
        if target.is_file():
            edges.append((target, match.start()))
    return edges


class Tree:
    """The workspace's Rust files, lexed only where a verdict needs it.

    Lexing all 1,033 files (22.6 MB) took 6.6 s, too slow for a pre-commit hook. A file is lexed
    when its raw text holds a candidate literal or name, or when it declares a module or include
    that leads to such a file; every other file is read once as raw text and never lexed."""

    def __init__(self, root: Path):
        self.root = root.resolve()
        self.raw = {
            p.resolve(): p.read_text(encoding="utf-8", errors="replace")
            for p in rust_source_files(self.root)
        }
        self.crates = {p: crate_root_of(p, self.root) for p in self.raw}
        self.lexed: dict[Path, SourceFile] = {}
        self._includers: dict[Path, list[Path]] = {}
        self._contexts: dict[Path, set[str]] = {}
        # Who might declare a file, indexed once from raw text: `mod key;` (rustfmt's spelling)
        # by module name, and every `"....rs"` string (an `include!` or a `#[path]`) by file
        # name. Every crate is indexed, since a build script may include another crate's file
        # (`er-game-base/build_vas.rs`). The two patterns have literal anchors and take ~0.02 s;
        # running the edge regexes over every file instead took ~0.7 s, and probing each target
        # with substring searches ~0.4 s.
        self.mod_index: dict[str, set[Path]] = {}
        self.file_index: dict[str, set[Path]] = {}
        for path, raw in self.raw.items():
            for match in MOD_INDEX.finditer(raw):
                self.mod_index.setdefault(match.group(1), set()).add(path)
            for match in RS_STRING_END.finditer(raw):
                start = max(raw.rfind('"', 0, match.start()), raw.rfind("/", 0, match.start())) + 1
                self.file_index.setdefault(raw[start : match.end() - 1], set()).add(path)

    def includers(self, path: Path) -> list[Path]:
        """Files whose raw text declares `path`: a superset (a commented-out `mod x;` counts),
        each confirmed against the includer's lexed code before it is used."""
        found = self._includers.get(path)
        if found is None:
            key = path.parent.name if path.name == "mod.rs" else path.stem
            possible = self.mod_index.get(key, set()) | self.file_index.get(path.name, set())
            found = []
            for other in sorted(possible):
                raw = self.raw[other]
                if other == path:
                    continue
                edges = declared_edges(other, self.crates[other], raw, raw)
                if any(target == path for target, _ in edges):
                    found.append(other)
            self._includers[path] = found
        return found

    def get(self, path: Path) -> SourceFile:
        src = self.lexed.get(path)
        if src is None:
            raw = self.raw[path]
            code = rust_code_only(raw, char_literal="single", blank_char_literals=True)
            src = SourceFile(path, self.crates[path], code, raw, test_regions(code))
            src.edges = [
                (target, inside(offset, src.tests))
                for target, offset in declared_edges(path, src.crate_root, code, raw)
            ]
            self.lexed[path] = src
        return src

    def seed(self, path: Path) -> str | None:
        rel = path.relative_to(self.root).parts
        if rel and rel[0] == "build-support":
            return "build"
        crate = self.crates[path]
        if crate is not None:
            inner = path.relative_to(crate).parts
            if inner == ("build.rs",):
                return "build"
            if inner and inner[0] in ("tests", "benches", "examples"):
                return "test"
            if inner in (("src", "lib.rs"), ("src", "main.rs")) or inner[:2] == ("src", "bin"):
                return "shipped"
        return None

    def contexts(self, path: Path, visiting: frozenset = frozenset()) -> set[str]:
        """`shipped`, `build`, `test`: what compiles `path`. An unreached file counts as shipped."""
        if path in self._contexts:
            return self._contexts[path]
        found: set[str] = set()
        seed = self.seed(path)
        if seed:
            found.add(seed)
        # A crate root, a build script or an integration test is compiled as what it is; another
        # file including it changes nothing this gate decides.
        for includer in [] if seed else sorted(self.includers(path)):
            if includer in visiting:
                continue
            for target, in_test in self.get(includer).edges:
                if target == path:
                    found |= {"test"} if in_test else self.contexts(includer, visiting | {path})
        if not found:
            found.add("shipped")  # unreached: err toward refusing
        if not visiting:
            self._contexts[path] = found
        return found


def scan(root: Path) -> list[str]:
    tree = Tree(root)
    root = tree.root
    findings: list[str] = []
    derived: dict[Path | None, set[str]] = {}
    allowed_decls: dict[Path, list[tuple[int, int]]] = {}
    shared_files: dict[Path | None, list[SourceFile]] = {}

    def report(src: SourceFile, pos: int, why: str) -> None:
        n = src.code.count("\n", 0, pos) + 1
        line = src.raw.split("\n")[n - 1].strip()
        findings.append(f"{src.path.relative_to(root)}:{n}: {why}\n    {line[:140]}")

    for path, raw in tree.raw.items():
        if not needs_lexing(raw):
            continue
        if not fixed_base_literals(tree.get(path).code):
            continue
        ctx = tree.contexts(path)
        if "shipped" not in ctx:
            continue
        src = tree.get(path)
        decl_spans = []
        if "build" in ctx:
            shared_files.setdefault(src.crate_root, []).append(src)
            names = derived.setdefault(src.crate_root, set())
            for item in CONST_ITEM.finditer(src.code):
                if inside(item.start(), src.tests):
                    continue
                if fixed_base_literals(item.group(2)):
                    names.add(item.group(1))
                    decl_spans.append((item.start(), item.end()))
            allowed_decls[src.path] = decl_spans
        for start, _end, image in fixed_base_literals(src.code):
            if inside(start, src.tests) or inside(start, decl_spans):
                continue
            report(
                src,
                start,
                f"absolute {image} VA at its preferred base in shipped code -- declare the RVA "
                "and add the running module's base",
            )

    # Names a build-shared file binds to a fixed-base value, followed through the const items
    # there that derive from them, then refused wherever shipped code uses them.
    for crate, names in derived.items():
        grew = True
        while grew:
            grew = False
            for src in shared_files.get(crate, []):
                for item in CONST_ITEM.finditer(src.code):
                    if item.group(1) in names or inside(item.start(), src.tests):
                        continue
                    if any(re.search(rf"\b{n}\b", item.group(2)) for n in names):
                        names.add(item.group(1))
                        allowed_decls.setdefault(src.path, []).append((item.start(), item.end()))
                        grew = True
        if not names:
            continue
        use = re.compile(r"\b(" + "|".join(sorted(names)) + r")\b")
        for path, raw in tree.raw.items():
            if tree.crates[path] != crate or not use.search(raw):
                continue
            if "shipped" not in tree.contexts(path):
                continue
            src = tree.get(path)
            spans = allowed_decls.get(path, [])
            for match in use.finditer(src.code):
                if inside(match.start(), src.tests) or inside(match.start(), spans):
                    continue
                report(
                    src,
                    match.start(),
                    f"`{match.group(1)}` holds a preferred-base address for the build script; "
                    "shipped code must use the running module's base",
                )
    return findings


# --------------------------------------------------------------------------------------------
# selftest
# --------------------------------------------------------------------------------------------
FIXTURE = {
    "crates/demo/Cargo.toml": '[package]\nname = "demo"\n',
    "crates/demo/build.rs": (
        "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/sites.rs\"));\n"
        "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/build_only.rs\"));\n"
        "const BUILD_SCRIPT_VA: u64 = 0x140644750;\n"
        "fn main() { let _ = GAME_IMAGE_BASE + 0x1_8000_0000; }\n"
    ),
    "crates/demo/build_only.rs": "const ONLY_FOR_BUILD_VA: u64 = 0x1_4076_6b00;\n",
    "crates/demo/sites.rs": (
        "#[allow(dead_code)]\nconst GAME_IMAGE_BASE: u64 = 0x1_4000_0000;\n"
        "#[allow(dead_code)]\nconst SITE_RVA: usize = 0x5fd3c0;\n"
        "#[allow(dead_code)]\nconst SITE_VA: u64 = GAME_IMAGE_BASE + SITE_RVA as u64;\n"
    ),
    "crates/demo/src/lib.rs": (
        "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/sites.rs\"));\n"
        "mod inner;\n"
        "#[cfg(test)]\nmod tests;\n"
        "pub const RAW_VTABLE_VA: usize = 0x142aa7ac8;\n"  # Bad raw VA
        "pub const DERIVED_VA: usize = 0x1_4000_0000 + SITE_RVA;\n"  # bad base + rva
        "pub const ERSC_VA: u64 = 0x1800241c0u64;\n"  # bad ersc VA
        "pub const DECIMAL_BASE: u64 = 5368709120;\n"  # bad decimal base
        "pub fn shipped() -> usize { GAME_IMAGE_BASE as usize + SITE_RVA }\n"  # bad shared name
        "pub fn shipped2() -> u64 { SITE_VA }\n"  # bad derived shared name
        "pub fn ok(base: usize) -> usize { base + SITE_RVA }\n"
        "// Ghidra: FUN_142aa7ac8 at 0x1_4000_0000 + rva\n"
        "/// `0x140886a50` in the RE notes.\n"
        "pub fn log() { let _ = \"vtable 0x142aa7ac8 (2.7.2.0)\"; }\n"
        "pub const HEAP: usize = 0x1_8e31_9ea0;\n"  # outside both images
        "pub const SMALL_RVA: usize = 0x2aa_7ac8;\n"
        "#[cfg(not(test))]\npub const NOT_TEST_VA: usize = 0x1_4000_1000;\n"  # Bad
        "#[cfg(all(test, windows))]\nmod win_tests { const B: usize = 0x1_4000_0000; }\n"
        "#[test]\nfn unit() { assert_eq!(0x1_4000_0000 + SITE_RVA, 0x1_405f_d3c0); }\n"
        "#[cfg(test)]\nmod more { #[test] fn t() { let _ = GAME_IMAGE_BASE; } }\n"
    ),
    "crates/demo/src/inner.rs": "pub(crate) const INNER_VA: usize = 0x1407b0a60;\n",  # Bad
    "crates/demo/src/tests.rs": "const FAKE_BASE: usize = 0x1_4000_0000;\n",
    "crates/demo/tests/it.rs": "const IT_BASE: usize = 0x1_4000_0000;\n",
    "build-support/prologue_build.rs": "fn base() -> u64 { 0x1_4000_0000 }\n",
}

EXPECTED_BAD = {
    ("crates/demo/src/lib.rs", 5),
    ("crates/demo/src/lib.rs", 6),
    ("crates/demo/src/lib.rs", 7),
    ("crates/demo/src/lib.rs", 8),
    ("crates/demo/src/lib.rs", 9),
    ("crates/demo/src/lib.rs", 10),
    ("crates/demo/src/lib.rs", 18),
    ("crates/demo/src/inner.rs", 1),
}


def selftest() -> int:
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for rel, body in FIXTURE.items():
            path = root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body, encoding="utf-8")
        findings = scan(root)
    got = set()
    for finding in findings:
        head = finding.split("\n", 1)[0]
        rel, line, _ = head.split(":", 2)
        got.add((rel, int(line)))
    for missing in sorted(EXPECTED_BAD - got):
        failures.append(f"not refused: {missing[0]}:{missing[1]}")
    for extra in sorted(got - EXPECTED_BAD):
        failures.append(f"refused but allowed by design: {extra[0]}:{extra[1]}")
    for failure in failures:
        print(f"selftest FAILED: {failure}", file=sys.stderr)
    if failures:
        for finding in findings:
            print(f"  finding: {finding}", file=sys.stderr)
        return 1
    print(f"check-no-fixed-base-va selftest: ok ({len(EXPECTED_BAD)} refusals, allowed cases clean)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--selftest", action="store_true", help="run against synthetic fixtures")
    parser.add_argument("--root", type=Path, default=REPO_ROOT, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.selftest:
        return selftest()
    started = time.monotonic()
    findings = scan(args.root)
    if findings:
        print("Absolute game VAs at a fixed image base in shipped code:", file=sys.stderr)
        for finding in findings:
            print(f"  {finding}", file=sys.stderr)
        print(
            "\nNot every process maps eldenring.exe at 0x1_4000_0000 or ersc.dll at 0x1_8000_0000. "
            "Declare the RVA and add the running module's base (er_game_base::mem::"
            "game_module_base(), or the base the resolver hands you). A Ghidra VA belongs in a "
            "comment; build scripts and tests may use the preferred base.",
            file=sys.stderr,
        )
        return 1
    print(f"check-no-fixed-base-va: ok ({time.monotonic() - started:.2f}s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
