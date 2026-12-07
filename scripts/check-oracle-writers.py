#!/usr/bin/env python3
"""Fail the build when a telemetry counter has no write site: read-but-unwritten, or declared-but-unwritten.

One walk, two verdicts. Until 2026-12-05 they were two gates, this file and a counter census
beside it, each walking the tree and carrying a copy of the same write rules; the census is
folded in here. Both verdicts are reported on every run, each against its own
allowlist, and each keeps the exact input and rules it had as a separate gate.

Read but never written (`oracle-writers-allowlist.txt`). A counter in `er-telemetry-core` that is
defined, re-exported and read once to emit an oracle -- but never written -- reports 0/false
forever. Nothing downstream can tell that apart from "the feature ran and did nothing", so the
oracle does not merely fail to inform, it actively misinforms. That is not hypothetical: on
2026-07-31 an agent cited `oracle_title_overlay_cover_render_calls=0` as proof the title cover
painted no pixels during a loading-screen gap and mis-framed a defect around it. Six counters
behind that family had no writers at all; a further 13 with the same shape were found by audit.
This verdict reads `crates/` only, as it always has.

Declared but never written (`counter-writers-allowlist.txt`). The verdict above fires only when
`writes == 0 and reads > 0`, so a counter that is declared, written nowhere and never `.load()`ed
is invisible to it by construction. That is most of the debt: on 2026-08-31 a census found 151 of
the 1,412 statics declared in `crates/er-telemetry-core/src/counters.rs` with no write site, and
only 14 of them were on the oracle allowlist. An unwritten counter is not inert:
  * it gets `.load()`ed later by someone who assumes a declared counter is a live counter, and the
    permanent 0 reads as "the feature ran and did nothing" (`PROFILE_DISPLAY_FRAMES_WINDOW` was
    scored against exactly that way);
  * it is already printed into a log line (`draws=`, `defer_*=`) where a human reads the 0 as a
    measurement;
  * it is `pub` and re-exported, so it looks like part of the telemetry contract.
This verdict reads every `.rs` in the tree (`repo_source_scan`, with `third_party/` kept and
`node_modules/` and `.beads/` pruned), plus generated `OUT_DIR` code under `target/` when present.

What counts as a write. Any of `.store` `.fetch_add` `.fetch_sub` `.fetch_max` `.fetch_min`
`.fetch_or` `.fetch_and` `.fetch_xor` `.fetch_nand` `.fetch_update` `.swap`
`.compare_exchange[_weak]`, matched across newlines because rustfmt wraps them
(`NAME\n    .fetch_add(1, ...)`), and optionally through an index (`NAME[i]`) for counter arrays.

CRUCIALLY, also `&NAME`: hook-original trampolines are handed to the MinHook installer by
reference (`MhHook::new(addr, detour, &TITLE_UPDATE_ORIG)`) and written through that pointer. A
naive scan flags all ~20 `*_ORIG` statics as dead. They are not. Omitting this rule was the
difference between a first audit reporting 86 dead counters and the true figure of 13.

That by-reference rule accepts a path qualifier (`&crate::map_confirm::ORIG_WARP_JOB_ASSEMBLER`),
because the installer and the trampoline do not have to live in the same module. Requiring a bare
name made this gate punish exactly the refactor it should be neutral about: moving a hook into its
own file turned a written static into a reported offender without changing one line of behaviour.

Two shapes look like `&NAME` and write nothing: `&& NAME.load(..)`, the second `&` of a boolean
and, and `let _ = &NAME;`, a discard binding. The two verdicts subtract the discard differently,
and both ways are kept exactly as they were: the read verdict cancels one `&NAME` per discard in
the file, the declared verdict drops every `&NAME` in a file that discards that name once.

Two rules only the declared verdict needs:
  1. Macro-constructed names. A write site can name a counter through `paste!`/`concat_idents!` or
     a `macro_rules!` `$name` substitution, in which case the literal identifier never appears at
     the write. Deleting such a counter on the strength of a name search is the failure mode this
     gate must not cause, so a file that writes an atomic through a constructed identifier makes
     the census undecidable and the gate refuses (exit 2) naming that file.
  2. Non-`.rs` write sites. Counters can be written from generated code emitted by a `build.rs`
     into `OUT_DIR`. Those files are scanned when present.

Usage:
  python3 scripts/check-oracle-writers.py            # both verdicts; exit 1 on any offender, 2 on a refusal
  python3 scripts/check-oracle-writers.py --list     # print every declared-but-unwritten name
  python3 scripts/check-oracle-writers.py --json P   # dump the declared-but-unwritten census to P
  python3 scripts/check-oracle-writers.py --selftest # built-in regression cases for both verdicts
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path
from typing import NamedTuple

sys.path.insert(0, str(Path(__file__).resolve().parent))
from repo_source_scan import rust_source_files  # noqa: E402

REPO = Path(__file__).resolve().parent.parent

# Definitions are collected from every scanned file, not just er-telemetry-core/src/counters.rs.
# That file holds ~1295 atomic statics but a further ~960 live in 84 other files
# (constants/autoload_state.rs, constants/system_quit.rs, the sibling DLL crates, ...), and auditing
# only the central file would give false assurance for more than a third of them.
DEF_RE = re.compile(
    r"(?:pub(?:\([a-z()]+\))?\s+)?static ([A-Z0-9_]+)\s*:\s*(?:Atomic\w+|\[\s*Atomic\w+)",
    re.MULTILINE,
)
# Every atomic RMW is a write (a boolean toggled with `ENABLED.fetch_xor(true, ..)` included); the
# list is the whole set.
WRITE_OPS = (
    "store|fetch_add|fetch_sub|fetch_max|fetch_min|fetch_or|fetch_and|fetch_xor"
    "|fetch_nand|fetch_update|swap"
    "|compare_exchange_weak|compare_exchange"
)

# `&NAME`, `&crate::map_confirm::NAME`, `&self::NAME`, `&super::hooks::NAME`, `&raw const NAME`.
# The qualifier is optional and bounded to path segments so it cannot swallow arbitrary text.
BY_REF_QUALIFIER = r"(?:(?:raw\s+(?:const|mut)\s+)?(?:(?:crate|self|super|[A-Za-z_]\w*)\s*::\s*)*)"

# One scan of a file yields every name it writes/reads: the identifier is a capture group, so the
# cost is one pass per file rather than one per (name, file) -- 2,645 names x ~900 files, which
# took this gate to ~30s, straight at the 30s per-command cap. Every declared counter name is
# SCREAMING_SNAKE and at least three characters, which is exactly what these groups match.
_NAME = r"([A-Z][A-Z0-9_]{2,})"
WRITE_ANY_RE = re.compile(
    rf"\b{_NAME}\b\s*(?:\[[^\]]{{0,64}}\])?\s*\.\s*(?:{WRITE_OPS})\s*\(", re.S
)
READ_ANY_RE = re.compile(rf"\b{_NAME}\b\s*(?:\[[^\]]{{0,64}}\])?\s*\.\s*load\s*\(", re.S)
# ...but only a real reference: `(?<!&)` refuses the second `&` of `&& NAME.load(..)`.
BY_REF_ANY_RE = re.compile(rf"(?<!&)&\s*{BY_REF_QUALIFIER}{_NAME}\b")
# `let _ = &NAME;` / `let _: &T = &crate::path::NAME;` -- a no-op, never a write.
DISCARD_REF_ANY_RE = re.compile(
    rf"let\s+_\s*(?::[^=]{{0,80}})?=\s*&\s*{BY_REF_QUALIFIER}{_NAME}\b"
)

# Where a name-based census cannot answer. If a file writes an atomic through an identifier it
# builds -- `$name.fetch_add(..)` in a `macro_rules!` body, or a `paste!`/`concat_idents!`
# construction sitting beside an atomic write -- the literal counter name never appears at the
# write site and searching for it proves nothing. It is deliberately narrow: a `$x:ident` parameter
# on its own is not enough, and neither is a `paste!` in a file that performs no atomic write.
MACRO_SUBST_WRITE_RE = re.compile(rf"\$\w+\s*\.\s*(?:{WRITE_OPS})\s*\(")
MACRO_IDENT_BUILD_RE = re.compile(r"paste\s*!|concat_idents\s*!|\[\s*<\s*\$")
ANY_WRITE_OP_RE = re.compile(rf"\.\s*(?:{WRITE_OPS})\s*\(")


# An inline-asm store is a write the name-based census cannot otherwise see.
#
# `crates/er-invasion-warp/src/lynchpin_use.rs` captures a register the game left in `r14` with a
# naked stub -- `mov qword ptr [rip + {slot}], r14` and `slot = sym SHOW_R14` -- which is a real
# store to a real static, written in the only place a register can be captured before the frame is
# built. Reading that as unwritten would have this gate demand the deletion of a counter the
# feature depends on.
#
# The rule is narrow on purpose: the binding must be a `sym` operand and the template must use it
# as the destination of a store. `mov r14, [rip + {slot}]` is a read and does not match, so a
# static that is only loaded from asm is still reported.
ASM_BLOCK_RE = re.compile(r"(?:naked_)?asm!\s*\((.*?)\)\s*;?", re.S)
ASM_SYM_OPERAND_RE = re.compile(r"(\w+)\s*=\s*sym\s+(\w+)")
ASM_STORE_MNEMONICS = "mov|movq|movl|xchg|add|sub|or|and|xor|inc|dec"


def asm_written_names(text: str) -> set[str]:
    """Every static this file stores into from an inline-asm template."""
    written: set[str] = set()
    for block in ASM_BLOCK_RE.findall(text):
        for binding, name in ASM_SYM_OPERAND_RE.findall(block):
            destination = re.compile(
                rf"\b(?:{ASM_STORE_MNEMONICS})\s+"
                rf"(?:(?:qword|dword|word|byte)\s+ptr\s*)?"
                rf"\[[^\]]*\{{{re.escape(binding)}\}}[^\]]*\]\s*,"
            )
            if destination.search(block):
                written.add(name)
    return written


def census_undecidable(text: str) -> bool:
    """True when this file could write a counter through an identifier it constructs."""
    if MACRO_SUBST_WRITE_RE.search(text):
        return True
    return bool(MACRO_IDENT_BUILD_RE.search(text) and ANY_WRITE_OP_RE.search(text))


class FileScan(NamedTuple):
    """Every match one file yields, computed once and read by both verdicts.

    A NamedTuple, not a dataclass: a dataclass under `from __future__ import annotations` looks its
    module up in `sys.modules`, which an `importlib` load of this dashed-name file never adds."""

    declared: list[str]
    writes: list[str]
    by_refs: list[str]
    discards: list[str]
    asm_writes: set[str]
    reads: list[str]
    undecidable: bool
    # The read verdict only looked for discards in a file containing the literal `let _`; a
    # discard spelled `let  _` or across a line break was a write to it. Kept as it was.
    has_let_underscore: bool


def scan_file(text: str) -> FileScan:
    return FileScan(
        declared=DEF_RE.findall(text),
        writes=WRITE_ANY_RE.findall(text),
        by_refs=BY_REF_ANY_RE.findall(text),
        discards=DISCARD_REF_ANY_RE.findall(text),
        asm_writes=asm_written_names(text),
        reads=READ_ANY_RE.findall(text),
        undecidable=census_undecidable(text),
        has_let_underscore="let _" in text,
    )


def scan_all(sources: dict[str, str]) -> dict[str, FileScan]:
    return {path: scan_file(text) for path, text in sources.items()}


def audit(
    sources: dict[str, str],
    counters_src: str = "",
    scans: dict[str, FileScan] | None = None,
) -> list[tuple[str, int]]:
    """Return [(name, read_count)] for counters that are read somewhere but never written."""
    if scans is None:
        scans = scan_all(sources)
    names = set(DEF_RE.findall(counters_src))
    writes: dict[str, int] = {}
    reads: dict[str, int] = {}
    for scan in scans.values():
        names.update(scan.declared)
        for n in scan.writes:
            writes[n] = writes.get(n, 0) + 1
        # One discard cancels one `&NAME` in the same file; the rest still count as writes.
        discarded: dict[str, int] = {}
        if scan.has_let_underscore:
            for n in scan.discards:
                discarded[n] = discarded.get(n, 0) + 1
        for n in scan.by_refs:
            if discarded.get(n):
                discarded[n] -= 1
                continue
            writes[n] = writes.get(n, 0) + 1
        for n in scan.asm_writes:
            writes[n] = writes.get(n, 0) + 1
        for n in scan.reads:
            reads[n] = reads.get(n, 0) + 1
    offenders: list[tuple[str, int]] = []
    for name in sorted(names):
        if writes.get(name, 0) == 0 and reads.get(name, 0) > 0:
            offenders.append((name, reads[name]))
    return offenders


def census(
    sources: dict[str, str],
    declared_from: str = "",
    scans: dict[str, FileScan] | None = None,
) -> dict:
    """Return the full picture: declared names, write/read/by-ref sites, macro quarantine."""
    if scans is None:
        scans = scan_all(sources)
    declared: dict[str, list[str]] = {}
    for name in DEF_RE.findall(declared_from):
        declared.setdefault(name, []).append("<declared_from>")
    writes: dict[str, list[str]] = {}
    reads: dict[str, int] = {}
    undecidable: list[str] = []
    for f, scan in scans.items():
        for name in scan.declared:
            declared.setdefault(name, []).append(f)
        if scan.undecidable:
            undecidable.append(f)
        for name in scan.writes:
            writes.setdefault(name, []).append(f)
        # A name discarded once in a file has none of that file's `&NAME` counted as a write.
        discarded = set(scan.discards)
        for name in scan.by_refs:
            if name in discarded:
                continue
            writes.setdefault(name, []).append(f)
        for name in scan.asm_writes:
            writes.setdefault(name, []).append(f)
        for name in scan.reads:
            reads[name] = reads.get(name, 0) + 1

    unwritten = sorted(n for n in declared if n not in writes)
    return {
        "declared": declared,
        "writes": writes,
        "reads": reads,
        "undecidable": sorted(undecidable),
        "unwritten": unwritten,
    }


ORACLE_ALLOWLIST = REPO / "scripts/oracle-writers-allowlist.txt"
COUNTER_ALLOWLIST = REPO / "scripts/counter-writers-allowlist.txt"


def load_allowlist(path: Path) -> set[str]:
    """Known-offender names carried as explicit debt. Blank lines and `#` comments ignored."""
    if not path.exists():
        return set()
    out: set[str] = set()
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if line:
            out.add(line)
    return out


# The walk the declared verdict always had: `.git`, `target`, `.worktrees` and `.claude` pruned
# (repo_source_scan's own set), plus `node_modules` and `.beads`, with `third_party` read.
CENSUS_ALSO_IGNORE = ("node_modules", ".beads")
CENSUS_KEEP = ("third_party",)


def repo_sources() -> dict[str, str]:
    """Every `.rs` in the tree except build outputs, plus any generated `.rs` under target/*/build.

    Keys are repo-relative. The walk is relative too: a `git worktree` lives at
    `<repo>/.worktrees/<name>`, so pruning on absolute path parts would skip a worktree's entire
    corpus -- the census once reported written counters as unwritten when run from one.
    """
    out: dict[str, str] = {}
    for p in rust_source_files(REPO, also_ignore=CENSUS_ALSO_IGNORE, keep=CENSUS_KEEP):
        try:
            out[str(p.relative_to(REPO))] = p.read_text(encoding="utf-8", errors="replace")
        except OSError:
            pass
    # Generated code emitted by a build script writes to OUT_DIR under target/. It is not tracked,
    # so it may be absent; when present it is a legitimate write site and must be scanned.
    gen_root = REPO / "target"
    if gen_root.is_dir():
        for p in gen_root.glob("*/*/build/*/out/**/*.rs"):
            try:
                out[str(p.relative_to(REPO))] = p.read_text(encoding="utf-8", errors="replace")
            except OSError:
                pass
    return out


def oracle_paths(sources: dict[str, str]) -> list[str]:
    """The read verdict's input: the files under `crates/`, which is all it ever read."""
    return [path for path in sources if Path(path).parts[:1] == ("crates",)]


def _selftest_read_verdict(failures: list[str]) -> None:
    counters = "\n".join(
        [
            "pub static WRITTEN_INLINE: AtomicUsize = AtomicUsize::new(0);",
            "pub static WRITTEN_WRAPPED: AtomicUsize = AtomicUsize::new(0);",
            "pub static WRITTEN_BY_REF: AtomicUsize = AtomicUsize::new(0);",
            "pub static WRITTEN_BY_REF_QUALIFIED: AtomicUsize = AtomicUsize::new(0);",
            "pub static WRITTEN_BY_RAW_REF: AtomicUsize = AtomicUsize::new(0);",
            "pub static WRITTEN_BY_XOR: AtomicBool = AtomicBool::new(false);",
            "pub static WRITTEN_INDEXED: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];",
            "pub static DEAD_READ_ONCE: AtomicUsize = AtomicUsize::new(0);",
            "pub static DEAD_BEHIND_LOGICAL_AND: AtomicUsize = AtomicUsize::new(0);",
            "pub static DEAD_BEHIND_DISCARD: AtomicUsize = AtomicUsize::new(0);",
            "pub static NEVER_TOUCHED: AtomicUsize = AtomicUsize::new(0);",
            "pub static WRITTEN_BY_ASM: AtomicUsize = AtomicUsize::new(0);",
            "pub static ONLY_LOADED_BY_ASM: AtomicUsize = AtomicUsize::new(0);",
        ]
    )
    sources = {
        "a.rs": (
            # A naked stub capturing a register into a static: a real store the name-based
            # census cannot see, because the counter's name appears only as a `sym` operand.
            "core::arch::naked_asm!(\n"
            '    "mov qword ptr [rip + {slot}], r14",\n'
            "    slot = sym WRITTEN_BY_ASM,\n"
            ");\n"
            "let z = WRITTEN_BY_ASM.load(Ordering::SeqCst);\n"
            # The same shape with the static as the source is a read, and must stay an offender.
            "core::arch::naked_asm!(\n"
            '    "mov r14, qword ptr [rip + {slot}]",\n'
            "    slot = sym ONLY_LOADED_BY_ASM,\n"
            ");\n"
            "let y = ONLY_LOADED_BY_ASM.load(Ordering::SeqCst);\n"
            "WRITTEN_INLINE.store(1, Ordering::SeqCst);\n"
            "let a = WRITTEN_INLINE.load(Ordering::SeqCst);\n"
            # rustfmt-wrapped write: the case a line-based scan misses
            "WRITTEN_WRAPPED\n    .fetch_add(1, Ordering::SeqCst);\n"
            "let b = WRITTEN_WRAPPED.load(Ordering::SeqCst);\n"
            # by-reference write through the hook installer
            "MhHook::new(addr, detour, &WRITTEN_BY_REF);\n"
            "let c = WRITTEN_BY_REF.load(Ordering::SeqCst);\n"
            # ... and the same write once the trampoline lives in another module. Regressed
            # 2026-08-12 when the world-map confirm hook moved into `map_confirm`: behaviour
            # identical, static still written by the installer, gate reported it as dead.
            "register_union_hook(a, h, &crate::map_confirm::WRITTEN_BY_REF_QUALIFIED);\n"
            "let e = crate::map_confirm::WRITTEN_BY_REF_QUALIFIED.load(Ordering::SeqCst);\n"
            # every atomic read-modify-write is a write, `fetch_xor` (a boolean toggle) included
            "let was = WRITTEN_BY_XOR.fetch_xor(true, Ordering::SeqCst);\n"
            "let g = WRITTEN_BY_XOR.load(Ordering::SeqCst);\n"
            "let p = &raw const WRITTEN_BY_RAW_REF;\n"
            "let f = WRITTEN_BY_RAW_REF.load(Ordering::SeqCst);\n"
            "WRITTEN_INDEXED[idx].fetch_add(1, Ordering::SeqCst);\n"
            "let d = WRITTEN_INDEXED[0].load(Ordering::SeqCst);\n"
            # the defect: read to emit an oracle, never written
            "push_json_usize(body, \"oracle_dead\", DEAD_READ_ONCE.load(Ordering::SeqCst));\n"
            # `&&` is not a reference: the `&` of a boolean and sits directly before the counter.
            "let ok = a != 0\n    && DEAD_BEHIND_LOGICAL_AND.load(Ordering::SeqCst) == 1;\n"
            # a discard binding is not a write, and the counter is still read to emit an oracle
            "let _ = &DEAD_BEHIND_DISCARD;\n"
            "push_json_usize(body, \"oracle_dead2\", DEAD_BEHIND_DISCARD.load(Ordering::SeqCst));\n"
        )
    }
    got = {n for n, _ in audit(sources, counters)}
    for name in (
        "WRITTEN_INLINE",
        "WRITTEN_WRAPPED",
        "WRITTEN_BY_REF",
        "WRITTEN_BY_REF_QUALIFIED",
        "WRITTEN_BY_RAW_REF",
        "WRITTEN_BY_XOR",
        "WRITTEN_INDEXED",
        "WRITTEN_BY_ASM",
    ):
        if name in got:
            failures.append(f"read verdict: {name} was flagged but IS written")
    for name in (
        "DEAD_READ_ONCE",
        "DEAD_BEHIND_LOGICAL_AND",
        "DEAD_BEHIND_DISCARD",
        "ONLY_LOADED_BY_ASM",
    ):
        if name not in got:
            failures.append(f"read verdict: {name} was NOT flagged but is read-only")
    if "NEVER_TOUCHED" in got:
        failures.append("read verdict: NEVER_TOUCHED was flagged; unread counters are out of scope")


def _selftest_declared_verdict(failures: list[str]) -> None:
    sources = {
        "decl.rs": "\n".join(
            [
                "pub static WRITTEN_INLINE: AtomicUsize = AtomicUsize::new(0);",
                "pub static WRITTEN_WRAPPED: AtomicUsize = AtomicUsize::new(0);",
                "pub static WRITTEN_BY_REF: AtomicUsize = AtomicUsize::new(0);",
                "pub static WRITTEN_BY_REF_QUALIFIED: AtomicUsize = AtomicUsize::new(0);",
                "pub static WRITTEN_BY_RAW_REF: AtomicUsize = AtomicUsize::new(0);",
                "pub static WRITTEN_BY_XOR: AtomicBool = AtomicBool::new(false);",
                "pub static WRITTEN_INDEXED: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];",
                "pub static WRITTEN_FROM_MACRO: AtomicUsize = AtomicUsize::new(0);",
                "pub static DEAD_READ_ONCE: AtomicUsize = AtomicUsize::new(0);",
                "pub static DEAD_NEVER_TOUCHED: AtomicUsize = AtomicUsize::new(0);",
                "pub static DEAD_BEHIND_LOGICAL_AND: AtomicUsize = AtomicUsize::new(0);",
                "pub static DEAD_BEHIND_DISCARD: AtomicUsize = AtomicUsize::new(0);",
                "pub static WRITTEN_BY_ASM: AtomicUsize = AtomicUsize::new(0);",
                "pub static DEAD_ONLY_LOADED_BY_ASM: AtomicUsize = AtomicUsize::new(0);",
            ]
        ),
        "writes.rs": (
            "WRITTEN_INLINE.store(1, Ordering::SeqCst);\n"
            "WRITTEN_WRAPPED\n    .fetch_add(1, Ordering::SeqCst);\n"
            "MhHook::new(addr, detour, &WRITTEN_BY_REF);\n"
            "register_union_hook(a, h, &crate::map_confirm::WRITTEN_BY_REF_QUALIFIED);\n"
            "let was = WRITTEN_BY_XOR.fetch_xor(true, Ordering::SeqCst);\n"
            "let p = &raw const WRITTEN_BY_RAW_REF;\n"
            "WRITTEN_INDEXED[idx].fetch_add(1, Ordering::SeqCst);\n"
            'push_json_usize(body, "oracle_dead", DEAD_READ_ONCE.load(Ordering::SeqCst));\n'
            # `&&` is not a reference. The `&` of a boolean and sits directly before the counter.
            "let ok = a != 0\n    && DEAD_BEHIND_LOGICAL_AND.load(Ordering::SeqCst) == 1;\n"
            # a discard binding is not a write
            "let _ = &DEAD_BEHIND_DISCARD;\n"
            # A naked stub capturing a register: the counter's name appears only as a `sym`
            # operand, so a name-based search at the store site finds nothing.
            "core::arch::naked_asm!(\n"
            '    "mov qword ptr [rip + {slot}], r14",\n'
            "    slot = sym WRITTEN_BY_ASM,\n"
            ");\n"
            # The same shape with the counter as the source is a read, and stays unwritten.
            "core::arch::naked_asm!(\n"
            '    "mov r14, qword ptr [rip + {slot}]",\n'
            "    slot = sym DEAD_ONLY_LOADED_BY_ASM,\n"
            ");\n"
        ),
        # Frozen negative. The literal `WRITTEN_FROM_MACRO` never appears at the write; the name
        # is pasted. An over-broad matcher that only searches for the literal calls it dead and a
        # deletion follows. The census must declare itself UNDECIDABLE here instead.
        "macro.rs": (
            "macro_rules! bump {\n"
            "    ($name:ident) => { $name.fetch_add(1, Ordering::SeqCst) };\n"
            "}\n"
            "paste! { [<WRITTEN _ FROM _ MACRO>].fetch_add(1, Ordering::SeqCst); }\n"
        ),
    }
    c = census(sources)
    unwritten = set(c["unwritten"])
    for name in (
        "WRITTEN_INLINE",
        "WRITTEN_WRAPPED",
        "WRITTEN_BY_REF",
        "WRITTEN_BY_REF_QUALIFIED",
        "WRITTEN_BY_RAW_REF",
        "WRITTEN_BY_XOR",
        "WRITTEN_INDEXED",
        "WRITTEN_BY_ASM",
    ):
        if name in unwritten:
            failures.append(f"declared verdict: {name} was flagged but IS written")
    for name in (
        "DEAD_READ_ONCE",
        "DEAD_NEVER_TOUCHED",
        "DEAD_BEHIND_LOGICAL_AND",
        "DEAD_BEHIND_DISCARD",
        "DEAD_ONLY_LOADED_BY_ASM",
    ):
        if name not in unwritten:
            failures.append(f"declared verdict: {name} was NOT flagged but has no write site")
    # ...and the blind: the macro file must make the census refuse, so nothing is deleted blind.
    if "macro.rs" not in c["undecidable"]:
        failures.append("macro.rs was not called undecidable; a pasted write would read as dead")
    # ...and the other direction of the same blind: a file that merely mentions an atomic, or merely
    # uses a `$x:ident` parameter, must not make the whole census refuse.
    benign = dict(sources)
    benign["benign.rs"] = (
        "macro_rules! trace { ($x:ident) => { println!(\"{}\", $x) }; }\n"
        "COUNTER.fetch_add(1, Ordering::SeqCst);\n"
    )
    if "benign.rs" in census(benign)["undecidable"]:
        failures.append("benign.rs was called undecidable; the refusal is over-broad")


def _selftest_shared_walk(failures: list[str]) -> None:
    """The two verdicts subtract a discard differently, and one scan must feed both unchanged."""
    text = (
        "pub static MIXED: AtomicUsize = AtomicUsize::new(0);\n"
        "let _ = &MIXED;\n"
        "MhHook::new(addr, detour, &MIXED);\n"
        "let v = MIXED.load(Ordering::SeqCst);\n"
    )
    sources = {"crates/x/src/lib.rs": text}
    scans = scan_all(sources)
    # The read verdict cancels one `&MIXED` and counts the installer's: written.
    if audit(sources, scans=scans):
        failures.append("shared walk: the read verdict no longer counts the second `&MIXED`")
    # The declared verdict drops both, because the file discards the name once: unwritten.
    if census(sources, scans=scans)["unwritten"] != ["MIXED"]:
        failures.append("shared walk: the declared verdict no longer drops every discarded `&MIXED`")
    # A precomputed scan and a fresh one give the same answers.
    if audit(sources) != audit(sources, scans=scans) or census(sources) != census(sources, scans=scans):
        failures.append("shared walk: a precomputed scan disagrees with a fresh one")
    # Only `crates/` feeds the read verdict.
    picked = oracle_paths({"crates/a/src/lib.rs": "", "tools/b/src/main.rs": "", "third_party/c.rs": ""})
    if picked != ["crates/a/src/lib.rs"]:
        failures.append(f"shared walk: oracle_paths picked {picked}")


def selftest() -> int:
    """Synthetic cases covering every rule of both verdicts, so the gate is not taken on faith."""
    failures: list[str] = []
    _selftest_read_verdict(failures)
    _selftest_declared_verdict(failures)
    _selftest_shared_walk(failures)
    if failures:
        for f in failures:
            print(f"[check-oracle-writers] SELFTEST FAIL: {f}")
        return 1
    print(
        "[check-oracle-writers] selftest ok (read verdict, 13 cases: inline, wrapped, by-ref, "
        "by-ref-qualified, by-raw-ref, xor, indexed, asm-store, dead, dead-behind-&&, "
        "dead-behind-discard, asm-load-only, unread; declared verdict, 15 cases: the same writes, "
        "dead-read, dead-untouched, undecidable-macro-write, benign-macro-not-undecidable; "
        "shared walk, 4 cases)"
    )
    return 0


def report_read_verdict(sources: dict[str, str], scans: dict[str, FileScan]) -> int:
    paths = oracle_paths(sources)
    if not paths:
        print("[check-oracle-writers] FATAL: no crate sources found")
        return 2
    offenders = audit({p: sources[p] for p in paths}, scans={p: scans[p] for p in paths})
    names = {n for n, _ in offenders}
    known = load_allowlist(ORACLE_ALLOWLIST)

    new = [(n, r) for n, r in offenders if n not in known]
    # An allowlist entry that is no longer an offender must be deleted from the list, not left to
    # rot. Enforcing that is what makes the list shrink-only: fixing a counter is not finished until
    # its line is gone, so the file is an honest running count of the remaining debt.
    stale = sorted(known - names)

    if not new and not stale:
        if known:
            print(
                f"[check-oracle-writers] ok -- no NEW read-but-unwritten offenders; {len(known)} "
                f"known remain in {ORACLE_ALLOWLIST.name} (er-effects-rs-56fx)"
            )
        else:
            print("[check-oracle-writers] ok -- every counter that is read is also written")
        return 0

    if new:
        print(
            f"[check-oracle-writers] FAIL: {len(new)} NEW counter(s) are READ but NEVER WRITTEN.\n"
            "A permanently-0 counter cannot be told apart from a feature that ran and did nothing,\n"
            "so the oracle it feeds misinforms. For each: wire a writer at the real site, or delete\n"
            "the counter AND the oracle it emits. Do not leave it emitting.\n"
        )
        for name, reads in new:
            print(f"    {name}  (read {reads}x, written 0x)")
    if stale:
        print(
            f"\n[check-oracle-writers] FAIL: {len(stale)} name(s) in {ORACLE_ALLOWLIST.name} are no "
            f"longer offenders.\nDelete them from {ORACLE_ALLOWLIST.name} -- the list may only shrink.\n"
        )
        for name in stale:
            print(f"    {name}")
    return 1


def report_declared_verdict(
    sources: dict[str, str], scans: dict[str, FileScan], list_all: bool, json_path: str | None
) -> int:
    c = census(sources, scans=scans)
    if c["undecidable"]:
        print(
            "[check-oracle-writers] REFUSING: "
            f"{len(c['undecidable'])} file(s) write an atomic through a CONSTRUCTED identifier, so a\n"
            "name-based census cannot prove any counter is unwritten. Resolve by hand -- do NOT delete\n"
            "a counter on this gate's say-so while these exist.\n"
        )
        for f in c["undecidable"]:
            print(f"    {f}")
        return 2
    known = load_allowlist(COUNTER_ALLOWLIST)
    offenders = list(c["unwritten"])
    new = [n for n in offenders if n not in known]
    stale = sorted(known - set(offenders))

    if json_path:
        Path(json_path).write_text(json.dumps(c, indent=1), encoding="utf-8")
    if list_all:
        for n in offenders:
            mark = "allowlisted" if n in known else "NEW"
            print(f"  {n:56} reads={c['reads'].get(n, 0):<4} decl={','.join(c['declared'][n])}  [{mark}]")

    if not new and not stale:
        print(
            f"[check-oracle-writers] ok -- {len(c['declared'])} counters declared, "
            f"{len(offenders)} unwritten and all in {COUNTER_ALLOWLIST.name}"
        )
        return 0
    if new:
        print(
            f"[check-oracle-writers] FAIL: {len(new)} counter(s) are DECLARED but NEVER WRITTEN.\n"
            "A counter with no write site reads 0/false forever, and 0 is indistinguishable from\n"
            "'the thing did not happen'. Wire the write at the real site, or delete the counter\n"
            "AND everything that prints it. Do not leave it declared.\n"
        )
        for n in new:
            print(f"    {n}  (declared {','.join(c['declared'][n])}, read {c['reads'].get(n, 0)}x)")
    if stale:
        print(
            f"\n[check-oracle-writers] FAIL: {len(stale)} name(s) in {COUNTER_ALLOWLIST.name} now "
            f"have a writer or are gone.\nDelete them from {COUNTER_ALLOWLIST.name} -- the list may "
            "only shrink.\n"
        )
        for n in stale:
            print(f"    {n}")
    return 1


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--selftest", action="store_true", help="run the built-in regression cases")
    ap.add_argument(
        "--list", action="store_true", help="print every declared-but-unwritten name, allowlisted or not"
    )
    ap.add_argument("--json", metavar="PATH", help="dump the declared-but-unwritten census as JSON")
    args = ap.parse_args()
    if args.selftest:
        return selftest()

    sources = repo_sources()
    if not sources:
        print("[check-oracle-writers] FATAL: no sources found")
        return 2
    # One scan per file, shared: the read verdict reads the `crates/` subset of the same scans.
    scans = scan_all(sources)
    read_rc = report_read_verdict(sources, scans)
    declared_rc = report_declared_verdict(sources, scans, args.list, args.json)
    # A refusal (2) outranks a failure (1): it says no verdict could be reached.
    if 2 in (read_rc, declared_rc):
        return 2
    return max(read_rc, declared_rc)


if __name__ == "__main__":
    sys.exit(main())
