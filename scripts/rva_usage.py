#!/usr/bin/env python3
"""Which constants this workspace uses as game addresses, derived from the call sites.

`check-expression-constants.py` builds its game-address population from this as well as the
`*RVA*` name filter. Spelling misses addresses: `_BOUND` names, `Enum::Variant as usize` aliases,
bare `rva: 0x...` fields, and (2026-08-30) all 27 functions `er-build-import-runtime` calls, so
the build importer applied nothing while its telemetry said success. A constant handed to an
address resolver is a game address by construction, so this reads the resolver argument lists.

It never decides from the value: admitting hex constants >= `0x1000` pulled in eleven
non-addresses, ten of them exactly `0x1000` (`MEM_COMMIT`, where `.text` begins). Nothing passes
`MEM_COMMIT` to a resolver.
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rva_role  # noqa: E402 - repo-local; the sys.path line above is what makes it work
from repo_source_scan import rust_source_files  # noqa: E402

# `resolve` last, so `resolve_all` and `resolve_game_address` are not clipped.
RESOLVERS = re.compile(r"\b(?:native::)?(?:resolve_all|resolve_game_address|resolve)\s*\(")
# Four or more characters; shorter runs are type parameters and enum discriminants.
IDENT = re.compile(r"\b([A-Z][A-Z0-9_]{3,})\b")
# `transmute(module_base + SOME_RVA)`, from crates not yet on the resolver.
TRANSMUTE = re.compile(
    r"transmute\s*(?:::<[^>]*>)?\s*\(\s*\w+\s*\+\s*([A-Z][A-Z0-9_]{3,})\b"
)
# A table field initialized from a named constant (`getter_rva: rva::GET_WEAPON_NAME_RVA,`): how
# the `MsgRepository` name getters reach the resolver through a returned variable, four of six
# never inside a resolver's argument list. Not `re.I`, which would widen `[A-Z]` to `usize`.
FIELD_CONST = re.compile(r"\b\w*(?:rva|RVA)\s*:\s*(?:\w+::)*([A-Z][A-Z0-9_]{3,})\b")


def _args_of_calls(text: str) -> list[str]:
    """The parenthesised argument text of every resolver call in `text`. Paren-balanced: one
    `resolve_all` array in the equip pass spans forty lines."""
    return [args for _, args in _calls_with_names(text)]


def _calls_with_names(text: str) -> list[tuple[str, str]]:
    """`(called name, parenthesised argument text)` for every resolver call in `text`."""
    out: list[tuple[str, str]] = []
    for match in RESOLVERS.finditer(text):
        name = re.sub(r"^native::|\s*\($", "", match.group(0))
        start = match.end() - 1
        depth = 0
        for index in range(start, len(text)):
            char = text[index]
            if char == "(":
                depth += 1
            elif char == ")":
                depth -= 1
                if depth == 0:
                    out.append((name, text[start : index + 1]))
                    break
    return out


# `resolve_call_site_rva(FUNCTION_RVA, offset, what)` and its band twin: only the first argument
# is an address. A local `let resolve = |offset: usize| resolve_call_site_rva(FN_RVA, offset, ..)`
# collides with `RESOLVERS`, so its offset arguments must not be priced as addresses.
CALL_SITE_RESOLVER = re.compile(r"\bresolve_call_site_(?:rva|band)\s*\(")
OFFSET_CLOSURE = re.compile(
    r"\blet\s+(\w+)\s*=\s*\|\s*(\w+)\s*(?::[^|]*)?\|[^;]*?\bresolve_call_site_(?:rva|band)\s*\("
    r"\s*[^,()]+,\s*(\w+)\s*[,)]"
)


def _offset_closures(text: str) -> set[str]:
    """Local closures whose parameter is the in-function offset of a call-site resolver."""
    return {m.group(1) for m in OFFSET_CLOSURE.finditer(text) if m.group(2) == m.group(3)}


def _first_argument(args: str) -> str:
    """The text of the first top-level argument of a parenthesised argument list."""
    depth = 0
    for index, char in enumerate(args):
        if char in "([{":
            depth += 1
        elif char in ")]}":
            depth -= 1
            if depth == 0:
                return args[1:index]
        elif char == "," and depth == 1:
            return args[1:index]
    return args[1:]


def used_as_game_address(text: str) -> set[str]:
    """Constant names `text` hands to an address resolver."""
    names: set[str] = set()
    offsets = _offset_closures(text)
    for match, args in _calls_with_names(text):
        if match in offsets:
            continue
        names |= set(IDENT.findall(args))
    for _, args in _balanced_args(text, CALL_SITE_RESOLVER):
        names |= set(IDENT.findall(_first_argument(args)))
    names |= set(TRANSMUTE.findall(text))
    names |= set(FIELD_CONST.findall(text))
    return names


def workspace_usage(repo: Path) -> set[str]:
    """Every such name across `crates/`; workspace-wide, since declaration and call site are often
    in different crates."""
    names: set[str] = set()
    for path in rust_source_files(repo / "crates"):
        names |= used_as_game_address(path.read_text(encoding="utf-8", errors="replace"))
    return names


# =============================================================================================
# The same question asked of a value with no name at all
# =============================================================================================
#
# An address that never becomes an identifier:
#
#     let g = |rva: u32| game_rva(rva).ok();
#     let repo_gate = g(0x0485cbec) ...
#
# Five are written that way in `menu_trace_hooks.rs` (2026-08-31; four had no ledger row). Only a
# literal handed to a resolver counts, never one compared, masked or passed to `VirtualAlloc`. A
# `let name = |P| ... RESOLVER(P) ...;` binding is followed one hop, in its own file; without the
# hop none of the five is found.
RVA_ARGUMENT_RESOLVERS = (
    # er-game-base's RVA -> running-build address gate.
    "game_rva",
    "game_rva_named",
    "game_rva_for_hook",
    "game_data_addr",
    "gated_game_fn",
    "resolve_game_address",
    "resolve_game_address_fmt",
    "resolve_detour_address",
    "resolve_call_site_rva",
    "resolve_call_site_band",
    # er-build-import-runtime's pair, also in `RESOLVERS`.
    "resolve_all",
    "resolve",
)
# Longest alternative first so `resolve` cannot clip `resolve_all`, and a leading path is allowed
# (`er_game_base::mem::game_rva(..)`, `crate::native::resolve(..)`).
_RESOLVER_NAME = (
    r"(?:[A-Za-z_]\w*\s*::\s*)*(?:"
    + "|".join(sorted(RVA_ARGUMENT_RESOLVERS, key=len, reverse=True))
    + r")"
)
RVA_RESOLVER_CALL = re.compile(r"\b" + _RESOLVER_NAME + r"\s*\(")
# `let g = |rva: u32| game_rva(rva).ok();` -- the binding, its parameter, and its body.
FORWARDING_CLOSURE = re.compile(r"\blet\s+(\w+)\s*=\s*\|\s*(\w+)\s*(?::[^|]*)?\|\s*([^;]*);")
# The forwarded parameter reaching a resolver, either as the first argument (`game_rva(rva)`) or
# behind a module base (`resolve(module_base, rva, "what")`).
_FORWARDS = r"\s*\(\s*(?:[\w.]+\s*,\s*)?{param}\s*[,)]"
HEX_LITERAL = re.compile(r"\b0[xX][0-9a-fA-F_]+\b")


def _balanced_args(text: str, pattern: re.Pattern) -> list[tuple[int, str]]:
    """`(offset of the open paren, the parenthesised argument text)` for every match of `pattern`,
    paren-balanced as in `_args_of_calls`."""
    out: list[tuple[int, str]] = []
    for match in pattern.finditer(text):
        start = match.end() - 1
        depth = 0
        for index in range(start, len(text)):
            char = text[index]
            if char == "(":
                depth += 1
            elif char == ")":
                depth -= 1
                if depth == 0:
                    out.append((start, text[start : index + 1]))
                    break
    return out


def forwarding_closures(blanked: str) -> set[str]:
    """Local bindings that hand their single parameter straight to an address resolver."""
    names: set[str] = set()
    for match in FORWARDING_CLOSURE.finditer(blanked):
        name, parameter, body = match.group(1), match.group(2), match.group(3)
        forwards = re.compile(_RESOLVER_NAME + _FORWARDS.format(param=re.escape(parameter)))
        if forwards.search(body):
            names.add(name)
    return names


def bare_resolver_addresses(text: str) -> list[tuple[int, int]]:
    """`[(line, value)]` for every bare hex literal `text` hands to an address resolver.

    Comments and strings are blanked first (`rva_role.blank_rust`), since log messages spell the
    addresses too. The caller filters `#[cfg(test)]` scopes.
    """
    blanked = rva_role.blank_rust(text)
    patterns = [RVA_RESOLVER_CALL]
    forwarders = forwarding_closures(blanked)
    if forwarders:
        patterns.append(
            re.compile(r"\b(?:" + "|".join(sorted(forwarders, key=len, reverse=True)) + r")\s*\(")
        )
    found: set[tuple[int, int]] = set()
    for pattern in patterns:
        for start, arguments in _balanced_args(blanked, pattern):
            for literal in HEX_LITERAL.finditer(arguments):
                line = blanked.count("\n", 0, start + literal.start()) + 1
                found.add((line, int(literal.group(0).replace("_", ""), 16)))
    return sorted(found)


# `#[cfg(test)]` then its `mod`, often with a doc comment between.
CFG_TEST_MOD = re.compile(r"#\[cfg\(test\)\]\s*(?://[^\n]*\n\s*)*(?:pub\s+)?mod\s+\w+\s*\{")


def test_module_spans(text: str) -> list[tuple[int, int]]:
    """Byte ranges of every `#[cfg(test)]` module in `text`.

    A test may declare an address to assert the workspace does not use it: `er-seamless-bugfixes`
    names `CHAINED_CONTINUATION_RVA = 0xc5_7666`, a `.pdata` chained-continuation record 0x86 bytes
    inside a live function. Test code is never resolved at runtime.
    """
    spans: list[tuple[int, int]] = []
    for match in CFG_TEST_MOD.finditer(text):
        depth = 0
        for index in range(match.end() - 1, len(text)):
            char = text[index]
            if char == "{":
                depth += 1
            elif char == "}":
                depth -= 1
                if depth == 0:
                    spans.append((match.start(), index + 1))
                    break
    return spans


def in_any_span(offset: int, spans: list[tuple[int, int]]) -> bool:
    """Whether `offset` falls inside one of `spans`."""
    return any(start <= offset < end for start, end in spans)


# ---------------------------------------------------------------------------------------------
# Frozen controls for the bare-literal reader
# ---------------------------------------------------------------------------------------------
#
# Frozen source, as `rva_role.CONTROL_ADDRESS` is, so a control keeps its meaning when the tree
# moves.

# The positive: the literal reaches a one-line closure that calls `game_rva`.
CONTROL_FORWARDED = """
pub fn subsystems() {
    let g = |rva: u32| game_rva(rva).ok();
    let repo_gate = g(0x0485cbec).and_then(|a| unsafe { safe_read_u8(a) });
    let csfile = g(0x03d5b0f8).and_then(|a| unsafe { safe_read_usize(a) });
    let _ = (repo_gate, csfile);
}
"""

# The same claim without the hop, so a reader that only ever learned the closure shape is caught.
CONTROL_DIRECT = """
pub fn direct(module_base: usize) -> usize {
    let addr = game_rva(0x3d5b078).unwrap_or(0);
    let other = crate::native::resolve(module_base, 0x672740, "SetReinforcement").unwrap_or(0);
    addr + other
}
"""

# The negative: non-addresses beside a forwarding closure, so only argument position counts.
# `0x1000` is `MEM_COMMIT`, where `.text` begins, and how a PE section boundary once reached
# `DETOUR_SAFE_1162_TO_1170`.
CONTROL_NOT_AN_ADDRESS = """
pub fn housekeeping(pointer: usize, size: usize, rva: u32) -> usize {
    let g = |rva: u32| game_rva(rva).ok();
    unsafe { VirtualAlloc(pointer, size, 0x1000, PAGE_READWRITE) };
    if rva < 0x4000000 && pointer > 0x10000 {
        return pointer + 0x88;
    }
    let _ = g;
    0
}
"""

# Prose and log strings are not uses.
CONTROL_PROSE = """
/// Reads the repository gate at 0x485cbec via game_rva(0x485cbec).
pub fn logged() {
    append_autoload_debug(format_args!("CAPSTATE: repo_gate(*0x14485cbec) -- game_rva(0x485cbec)"));
}
"""


def control_failures() -> list[str]:
    """The fixture half of the bare-literal contract, runnable without a tree sweep."""
    failures: list[str] = []

    def values(source: str) -> set[int]:
        return {value for _line, value in bare_resolver_addresses(source)}

    forwarded = values(CONTROL_FORWARDED)
    if forwarded != {0x485CBEC, 0x3D5B0F8}:
        failures.append(
            f"a bare literal handed to a one-hop forwarding closure was missed: got "
            f"{sorted(hex(v) for v in forwarded)}, expected 0x485cbec and 0x3d5b0f8. That is the "
            "exact shape of all five such addresses in crates/; without the hop the population is "
            "empty and the hole is open again."
        )
    direct = values(CONTROL_DIRECT)
    if direct != {0x3D5B078, 0x672740}:
        failures.append(
            f"a bare literal passed straight to a resolver was missed: got "
            f"{sorted(hex(v) for v in direct)}, expected 0x3d5b078 and 0x672740"
        )
    negative = values(CONTROL_NOT_AN_ADDRESS)
    if negative:
        failures.append(
            f"non-addresses were reported as addresses: {sorted(hex(v) for v in negative)}. "
            "0x1000/0x4000000/0x10000/0x88 are a Win32 flag, two window bounds and a struct "
            "offset; admitting 0x1000 is how a PE section boundary reached "
            "DETOUR_SAFE_1162_TO_1170. The matcher is deciding from something other than the "
            "argument position."
        )
    prose = values(CONTROL_PROSE)
    if prose:
        failures.append(
            f"an address spelled only in a comment or a log string was reported: "
            f"{sorted(hex(v) for v in prose)}. Comment/string blanking is not running, so every "
            "logged address in the tree is about to enter a ledger."
        )

    # Non-vacuity: with the resolver matcher blinded (a value swap) both positives must vanish.
    global RVA_RESOLVER_CALL, _RESOLVER_NAME
    keep_call, keep_name = RVA_RESOLVER_CALL, _RESOLVER_NAME
    try:
        RVA_RESOLVER_CALL = re.compile(r"\bthis_matches_nothing_at_all\s*\(")
        _RESOLVER_NAME = r"this_matches_nothing_at_all"
        if values(CONTROL_DIRECT) or values(CONTROL_FORWARDED):
            failures.append(
                "the reader still found literals after the resolver matcher was blinded, so the "
                "controls above prove nothing about what does the work"
            )
    finally:
        RVA_RESOLVER_CALL, _RESOLVER_NAME = keep_call, keep_name
    return failures


def selftest() -> int:
    """Prove the matcher catches the shapes that defeated the name scan, and no others."""
    multiline = (
        "let [a, b] = crate::native::resolve_all(\n"
        "    module_base,\n"
        "    [\n"
        "        (GET_WEAPON_NAME, \"MsgRepositoryImp::GetWeaponName\"),\n"
        "        (\n"
        "            SET_REINFORCEMENT,\n"
        "            \"SetReinforcement\",\n"
        "        ),\n"
        "    ],\n"
        ")?;"
    )
    found = used_as_game_address(multiline)
    assert "GET_WEAPON_NAME" in found and "SET_REINFORCEMENT" in found, (
        f"a resolver argument spanning several lines was missed: {sorted(found)}"
    )

    single = "let g = crate::native::resolve(module_base, EQUIP_PERMISSION_GATE, \"gate\");"
    assert "EQUIP_PERMISSION_GATE" in used_as_game_address(single)

    legacy = "let f: F = unsafe { transmute(module_base + GET_MAIN_PLAYER_STATS) };"
    assert "GET_MAIN_PLAYER_STATS" in used_as_game_address(legacy)

    # Stored in a table field; the name never occurs inside the resolver call.
    stored = "NameSource { kind: Kind::Weapon, getter_rva: rva::GET_WEAPON_NAME },"
    assert "GET_WEAPON_NAME" in used_as_game_address(stored), (
        "an address held in a table field was missed; four of the six name getters reach the "
        "resolver only this way"
    )

    flags = "const MEM_COMMIT: u32 = 0x1000;\nVirtualAlloc(p, n, MEM_COMMIT, PAGE_READWRITE);"
    assert "MEM_COMMIT" not in used_as_game_address(flags), (
        "a non-address constant was admitted; the value heuristic this module rejects is back"
    )

    # A local `resolve` closure forwards an in-function offset; only the function RVA is priced.
    call_site = (
        "let resolve = |offset: usize| {\n"
        "    er_game_base::game_build::resolve_call_site_rva(\n"
        "        SCALEFORM_DESC_ADVANCE_RVA,\n"
        "        offset,\n"
        "        \"scaleform descriptor advance\",\n"
        "    )\n"
        "    .map(|rva| base + rva)\n"
        "};\n"
        "let (Some(site), Some(resume)) = (resolve(PAGE_ROLL_LOAD), resolve(EPILOGUE_JOIN)) else {"
    )
    found = used_as_game_address(call_site)
    assert "SCALEFORM_DESC_ADVANCE_RVA" in found, (
        f"the function RVA of a call-site resolver was not priced: {sorted(found)}"
    )
    assert not {"PAGE_ROLL_LOAD", "EPILOGUE_JOIN"} & found, (
        f"in-function offsets were priced as game addresses: {sorted(found)}"
    )
    # Same closure name, but it forwards an address: still priced.
    forwarding = (
        "let resolve = |rva: usize| resolve_game_address(base + rva, \"x\");\n"
        "let f = resolve(SOME_FUNCTION_RVA);"
    )
    assert "SOME_FUNCTION_RVA" in used_as_game_address(forwarding), (
        "a closure forwarding an address was mistaken for an offset closure"
    )
    # Non-vacuity: with the offset-closure detector blinded the offsets come back.
    global OFFSET_CLOSURE
    keep_offsets = OFFSET_CLOSURE
    try:
        OFFSET_CLOSURE = re.compile(r"\bthis_matches_nothing_at_all\b")
        assert "EPILOGUE_JOIN" in used_as_game_address(call_site), (
            "blinding the offset-closure detector did not change the result; the case is vacuous"
        )
    finally:
        OFFSET_CLOSURE = keep_offsets

    # Non-vacuity: blinded, the multi-line case must fail.
    global RESOLVERS
    keep = RESOLVERS
    try:
        RESOLVERS = re.compile(r"\bthis_matches_nothing_at_all\s*\(")
        blinded = used_as_game_address(multiline)
        assert "GET_WEAPON_NAME" not in blinded, (
            "the matcher still reported a name after being blinded, so the assertions above "
            "prove nothing about the matcher"
        )
    finally:
        RESOLVERS = keep

    # Test-module spans, and the negative fixture that made them necessary.
    src = (
        "const LIVE_RVA: usize = 0x111;\n"
        "#[cfg(test)]\n"
        "mod tests {\n"
        "    const CHAINED_CONTINUATION_RVA: usize = 0xc5_7666;\n"
        "    fn inner() { if x { y } }\n"
        "}\n"
    )
    spans = test_module_spans(src)
    assert len(spans) == 1, f"expected one test module, got {spans}"
    assert in_any_span(src.index("CHAINED_CONTINUATION_RVA"), spans), (
        "the negative fixture was not recognised as test-only"
    )
    assert not in_any_span(src.index("LIVE_RVA"), spans), (
        "a production constant was swallowed by the test span; the brace match ran long"
    )

    bare = control_failures()
    for failure in bare:
        print(f"FAIL: {failure}")
    if bare:
        return 1

    print("scripts/rva_usage.py: selftest OK (5 shapes matched, 1 rejected, "
          "test-module spans bounded, blinding observed; bare-literal controls: "
          "2 positives, 2 negatives, blinding observed)")
    return 0


if __name__ == "__main__":
    raise SystemExit(selftest())
