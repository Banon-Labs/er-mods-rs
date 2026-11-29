#!/usr/bin/env python3
"""Which symbol declares this address? Every spelling this tree uses, or an honest "I cannot tell".

A regex over spellings misses addresses declared as enum discriminants, through module paths or
aliases (`MenuJobWait = 0x00b0d400` in `#[repr(u32)] enum MenuTraceRva`, reached as
`TITLE_MENU_JOB_WAIT_RVA`). So this module reads every declaration form in `crates/`, evaluates
each to a number, and matches on values.

"I found no reference" and "there is no reference" must not print the same sentence. The residue
is the declarations whose right-hand side could not be evaluated; while it is non-empty any of
them could be the address. `claims()` returns `proven_unclaimed` apart from `found_nothing`, True
only when

  * the walk read files (a scan that read nothing must never look like a clean scan);
  * No declaration in the integer-valued universe resolved to the address;
  * No bare hex literal of the address occurs in code (a `rva: 0xaec480` table field claims an
    address with no constant name at all -- er-reload-trace shipped exactly that); and
  * the residue that could hold this address is empty.

A caller may only advise deletion when `proven_unclaimed` is True.

The universe: an integer-typed `const`/`static`, an integer-repr enum's discriminant, an element
of an integer array/slice/tuple, or an integer `Range` band. Three classes are subtracted, each by
what the thing is rather than what it is called:

  * a non-integer type. A `&str` cannot hold an address, so an unevaluated one does not weaken the
    proof;
  * a type too narrow for the address being asked about. A `u8` cannot be 0x7ad710, so an
    unevaluated `&[u8; 64]` byte string is not a declaration that might be it. This is
    query-relative: the residue is smaller for a large address than for a small one;
  * a value composed only of Rust type layout -- `offset_of!`, `size_of`, `align_of` and integer
    literals, recursively. Those are lengths and intra-struct offsets, not addresses in
    eldenring.exe's image. A constant that adds a layout quantity to something else is not in this
    class and stays in the residue.

Measured 2026-08-30: 5124 address-capable declarations, 285 unevaluated, 219 of them
layout-derived, 66 unread, 4 wide enough to hold a `.text` RVA.

    python3 scripts/rva_symbols.py 0xb0efd0        # who declares this address
    python3 scripts/rva_symbols.py 0x140b0efd0     # VA or RVA, both accepted
    python3 scripts/rva_symbols.py --residue       # what the resolver could not evaluate
    python3 scripts/rva_symbols.py --residue 0x7ad710   # ...only the ones wide enough to be it
    python3 scripts/rva_symbols.py --selftest
"""

import argparse
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CRATES = os.path.join(ROOT, "crates")
IMAGE_BASE = 0x140000000

# The sibling `fromsoftware-rs` checkout the crates path-depend on (`eldenring` and `shared` are
# the only two, checked 2026-08-30). Read only for type layout and macro-sourced associated
# consts, never as a source of address declarations: nothing here enters `files_read`, `decls`,
# `text` or the universe. An absent checkout makes every reader a no-op.
FROMSOFT_TYPE_ROOTS = [
    os.path.normpath(os.path.join(ROOT, "..", "fromsoftware-rs", "crates", "eldenring")),
    os.path.normpath(os.path.join(ROOT, "..", "fromsoftware-rs", "crates", "shared")),
]


# --------------------------------------------------------------------------------------------
# Source text
# --------------------------------------------------------------------------------------------


def code_only(text):
    """`text` with every Rust comment and string body blanked to spaces, offsets preserved.

    Shared with `check-stale-rva-calls.py`. Prose and quoted examples that mention an address are
    not claims on it, and nothing either gate looks for can live inside a string literal.

    Comments and strings are parsed together, because each can quote the other:
    a `//` inside a string does not open a comment, and a `"` inside a comment does not open a
    string. Getting that backwards would blank live code. Block comments nest, as they do in Rust;
    raw strings honour their hash count; and a `'` is a char literal only when it closes,
    otherwise it is a lifetime and is stepped over.
    """
    out = list(text)
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c == "/" and i + 1 < n and text[i + 1] == "/":
            while i < n and text[i] != "\n":
                out[i] = " "
                i += 1
            continue
        if c == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 0
            while i < n:
                if text.startswith("/*", i):
                    depth += 1
                    out[i] = out[i + 1] = " "
                    i += 2
                    continue
                if text.startswith("*/", i):
                    depth -= 1
                    out[i] = out[i + 1] = " "
                    i += 2
                    if depth == 0:
                        break
                    continue
                if text[i] != "\n":
                    out[i] = " "
                i += 1
            continue
        if c == "r" and i + 1 < n and text[i + 1] in '#"':
            j = i + 1
            hashes = 0
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                close = '"' + "#" * hashes
                end = text.find(close, j + 1)
                stop = n if end < 0 else end
                for k in range(j + 1, stop):
                    if text[k] != "\n":
                        out[k] = " "
                i = n if end < 0 else end + len(close)
                continue
        if c == '"':
            i += 1
            while i < n:
                if text[i] == "\\":
                    out[i] = " "
                    if i + 1 < n and text[i + 1] != "\n":
                        out[i + 1] = " "
                    i += 2
                    continue
                if text[i] == '"':
                    i += 1
                    break
                if text[i] != "\n":
                    out[i] = " "
                i += 1
            continue
        if c == "'":
            if i + 2 < n and text[i + 1] == "\\":
                end = text.find("'", i + 2)
                i = n if end < 0 else end + 1
                continue
            if i + 2 < n and text[i + 2] == "'":
                i += 3
                continue
            i += 1  # a lifetime, not a literal
            continue
        i += 1
    return "".join(out)


def rust_sources(root=None):
    """Every `.rs` file under `crates/`, as absolute paths, `target/` excluded."""
    base = CRATES if root is None else root
    out = []
    for dirpath, dirnames, filenames in os.walk(base):
        dirnames[:] = [d for d in dirnames if d != "target"]
        out.extend(os.path.join(dirpath, name) for name in filenames if name.endswith(".rs"))
    return sorted(out)


# --------------------------------------------------------------------------------------------
# Declaration forms
# --------------------------------------------------------------------------------------------

# The residue is counted over these types only. `Range` is in because a band constant claims
# every address inside it; arrays/slices because a table claims each element.
INT_SCALAR = r"(?:usize|isize|u8|u16|u32|u64|u128|i8|i16|i32|i64|i128)"
INT_TYPE = re.compile(
    r"^\s*(?:&'?\w*\s*)?(?:\[\s*)?"
    r"(?:(?:core|std)::(?:primitive|ops)::)?"
    r"(?:Range(?:Inclusive)?\s*<\s*)?"
    r"(?:\(\s*)?"
    + INT_SCALAR
    + r"\b"
)

# Found by its head, then scanned with bracket depth: `[usize; 2]` puts a `;` in the type and
# `assert!(A == B)` an `=` in the expression, so no single regex fence works.
DECLARATION_HEAD = re.compile(
    r"(?:^|[\s;{}()])(?:pub(?:\s*\([^)]*\))?\s+)?(const|static)\s+(?:mut\s+)?"
    r"([A-Za-z_][A-Za-z0-9_]*)\s*:"
)


def _scan_declaration(text, start):
    """From just after `NAME:`, return `(type, expr, end)` or None. Bracket-aware."""
    depth, i, n = 0, start, len(text)
    type_end = None
    while i < n:
        c = text[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            if depth == 0:
                return None
            depth -= 1
        elif depth == 0 and c == "=" and text[i - 1] not in "=!<>" and text[i + 1 : i + 2] != "=":
            type_end = i
            break
        elif depth == 0 and c == ";":
            return None  # a declaration with no initialiser (a trait const, an `extern` static)
        i += 1
    if type_end is None:
        return None
    depth, i = 0, type_end + 1
    while i < n:
        c = text[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif depth == 0 and c == ";":
            return text[start:type_end].strip(), text[type_end + 1 : i].strip(), i
        i += 1
    return None
ENUM_HEAD = re.compile(
    r"(?:#\[\s*repr\s*\(\s*([A-Za-z0-9_]+)\s*\)\s*\]\s*)?"
    r"(?:pub(?:\s*\([^)]*\))?\s+)?enum\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<[^>{]*>\s*)?\{"
)
# `use a::b::OLD as NEW;` and `use a::{B as C, D as E};`: another name for a claiming symbol.
USE_LINE = re.compile(r"(?:^|[\s;{}])(?:pub(?:\s*\([^)]*\))?\s+)?use\s+([^;]+);", re.S)
# The lookbehind keeps `x007a7b60` in `0x007a7b60` from reading as a name, and leaves a `.method`
# as punctuation for the arithmetic filter to reject.
IDENTIFIER = re.compile(
    r"(?<![0-9A-Za-z_.])[A-Za-z_][A-Za-z0-9_]*(?:\s*::\s*[A-Za-z_][A-Za-z0-9_]*)*"
)
HEX_LITERAL = re.compile(r"\b0[xX][0-9a-fA-F_]+\b")
DEC_LITERAL = re.compile(r"(?<![\w.])[0-9][0-9_]*(?![\w.])")

BUILTIN = {
    "true": 1,
    "false": 0,
    "i8::MIN": -(1 << 7),
    "i16::MIN": -(1 << 15),
    "i32::MIN": -(1 << 31),
    "i64::MIN": -(1 << 63),
    "isize::MIN": -(1 << 63),
    "i32::MAX": (1 << 31) - 1,
    "usize::BITS": 64,
    "u64::BITS": 64,
    "u32::BITS": 32,
    "u16::BITS": 16,
    "u8::BITS": 8,
    "usize::MAX": (1 << 64) - 1,
    "u64::MAX": (1 << 64) - 1,
    "u32::MAX": (1 << 32) - 1,
    "u16::MAX": (1 << 16) - 1,
    "u8::MAX": 0xFF,
    "i64::MAX": (1 << 63) - 1,
    "usize::MIN": 0,
    "u32::MIN": 0,
    "u64::MIN": 0,
}

ARITHMETIC_ONLY = re.compile(r"^[0-9a-fA-FxXoObB_+\-*/%()<>|&^~! ]*$")

# A single-expression `const fn` call is inlined with its arguments substituted, so a value such
# as `portrait_step_bit(2) | portrait_step_bit(4)` (a wide `usize`) leaves the residue. Bodies with
# `;`, `let`, `if`, `match` or a block are control flow and are not guessed at. Arguments are
# parenthesized so precedence survives; the depth bound stops self-recursion.
CONST_FN_HEAD = re.compile(
    r"\bconst\s+fn\s+([A-Za-z_]\w*)\s*\(", re.M
)
CONST_FN_INLINE_DEPTH = 4

# A `u8` cannot hold 0x7ad710 whatever fills it, so a too-narrow declaration leaves the residue
# soundly.
SCALAR_WIDTH = re.compile(r"\b(" + INT_SCALAR + r")\b")
WIDTH = {
    "u8": 8, "i8": 7, "u16": 16, "i16": 15, "u32": 32, "i32": 31,
    "u64": 64, "i64": 63, "u128": 128, "i128": 127, "usize": 64, "isize": 63,
}

# (size, align) in bytes on x86_64-pc-windows-msvc, the game DLLs' only target. An unlisted type
# stays unresolved.
PRIMITIVE_SIZE_ALIGN = {
    "u8": (1, 1), "i8": (1, 1), "bool": (1, 1),
    "u16": (2, 2), "i16": (2, 2),
    "u32": (4, 4), "i32": (4, 4), "f32": (4, 4), "char": (4, 4),
    "u64": (8, 8), "i64": (8, 8), "f64": (8, 8),
    "usize": (8, 8), "isize": (8, 8),
    "u128": (16, 16), "i128": (16, 16),
}


def _can_hold(type_text, value):
    """Could a declaration of this type hold `value`? Unknown type -> yes, and stays residue."""
    found = SCALAR_WIDTH.search(type_text or "")
    if not found:
        return True
    bits = WIDTH.get(found.group(1))
    return True if bits is None else value < (1 << bits)


# `offset_of!`, `size_of` and `align_of` compute our own types' layout, never an address in
# eldenring.exe. A declaration built only from them and literals, recursively, leaves the residue;
# `SOME_RVA + size_of::<T>()` does not, since the other operand could be an address.
LAYOUT_CALL = re.compile(
    r"(?:[A-Za-z_]\w*\s*::\s*)*(?:offset_of|size_of|align_of|size_of_val)\s*(?:!|::\s*<[^<>]*>)?\s*\("
)


def _strip_layout_calls(expr):
    """`(expr with every layout intrinsic replaced by 0, how many were replaced)`."""
    removed = 0
    while True:
        found = LAYOUT_CALL.search(expr)
        if not found:
            return expr, removed
        depth, i = 0, found.end() - 1
        while i < len(expr):
            if expr[i] == "(":
                depth += 1
            elif expr[i] == ")":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        expr = expr[: found.start()] + "0" + expr[i + 1 :]
        removed += 1


# --------------------------------------------------------------------------------------------
# Rust type layout, evaluated: the number a layout intrinsic computes, read from the `#[repr(C)]`
# struct/enum/bitfield definitions in this tree and `fromsoftware-rs` (e.g. `CHR_ASM_UNKD4_OFFSET`
# resolves to 0xd4, matching the ctor's `movq $-1,0xd4(%rsi)`). Every step fails closed: an
# unknown type, an ambiguous name or a non-`repr(C)` struct gives None, never a guess.
REPR_C = re.compile(r"repr\s*\(\s*C\b")
# For layout only: admits `#[derive(..)]` after `#[repr(u32)]`. Kept apart from `ENUM_HEAD` so the
# address-claim scanner's set of variants is unchanged.
ENUM_TYPE_HEAD = re.compile(
    r"#\s*\[\s*repr\s*\(\s*([A-Za-z0-9_]+)\s*\)\s*\]\s*"
    r"(?:#\s*\[[^\[\]]*\]\s*)*"
    r"(?:pub(?:\s*\([^)]*\))?\s+)?enum\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<[^>{]*>\s*)?\{"
)
STRUCT_HEAD = re.compile(
    r"((?:#\s*\[[^\[\]]*\]\s*)+)(?:pub(?:\s*\([^)]*\))?\s+)?struct\s+([A-Za-z_]\w*)\b"
)
FIELD_RE = re.compile(
    r"^(?:#\s*\[[^\[\]]*\]\s*)*(?:pub(?:\s*\([^)]*\))?\s+)?([A-Za-z_]\w*)\s*:\s*(.+)$", re.S
)
# `bitfield! { ... pub struct GaitemHandle(u32); ... }`: sized as its inner primitive.
BITFIELD_MACRO = re.compile(r"\bbitfield!\s*\{")
BITFIELD_STRUCT_LINE = re.compile(r"\bstruct\s+([A-Za-z_]\w*)\s*\(\s*([A-Za-z_][\w:]*)\s*\)\s*;")
# `solo_params!( (SpEffectParam, SP_EFFECT_PARAM_ST, 15), .. )` in fromsoftware-rs's
# `solo_param_repository.rs` generates `const INDEX: u32 = 15`; the invocation is the only place
# the value is spelled out.
SOLO_PARAMS_CALL = re.compile(r"\bsolo_params!\s*\(")
SOLO_PARAM_TUPLE = re.compile(
    r"^\(\s*([A-Za-z_]\w*)\s*,\s*([A-Za-z_][\w:<>]*)\s*,\s*(.+?)\s*\)$", re.S
)
# Substituted as digits before the arithmetic evaluator runs.
OFFSET_OF_RE = re.compile(
    r"(?:[A-Za-z_]\w*\s*::\s*)*offset_of\s*!\s*\(\s*([A-Za-z_][\w:]*)\s*,\s*([A-Za-z_][\w.]*)\s*\)"
)
SIZE_OF_TURBOFISH = re.compile(
    r"(?:[A-Za-z_]\w*\s*::\s*)*size_of\s*::\s*<\s*([^<>]+?)\s*>\s*\(\s*\)"
)
ALIGN_OF_TURBOFISH = re.compile(
    r"(?:[A-Za-z_]\w*\s*::\s*)*align_of\s*::\s*<\s*([^<>]+?)\s*>\s*\(\s*\)"
)


def _scan_balanced(text, open_index, open_char, close_char):
    """Index of the `close_char` matching the `open_char` at `open_index`, or None."""
    depth, i, n = 0, open_index, len(text)
    while i < n:
        if text[i] == open_char:
            depth += 1
        elif text[i] == close_char:
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return None


def _skip_to_struct_open(text, start):
    """`(index, char)` of the first top-level `{`/`(`/`;` at/after `start`, `<...>` skipped
    (a bound like `<T: Fn() -> X>` holds a `(`)."""
    i, n, angle = start, len(text), 0
    while i < n:
        c = text[i]
        if c == "<":
            angle += 1
        elif c == ">":
            angle = max(0, angle - 1)
        elif angle == 0 and c in "{(;":
            return i, c
        i += 1
    return None, None


def _round_up(value, align):
    if align <= 1:
        return value
    return (value + align - 1) // align * align


class Decl:
    """One declaration, with everything a failure message needs to be actionable."""

    __slots__ = (
        "path", "line", "symbol", "owner", "form", "type_text", "expr", "value", "band",
    )

    def __init__(self, path, line, symbol, owner, form, type_text, expr):
        self.path, self.line, self.symbol, self.owner = path, line, symbol, owner
        self.form, self.type_text, self.expr = form, type_text, expr
        self.value = None  # set[int] of every integer the expression yields
        self.band = None  # list[(lo, hi)] for range constants

    @property
    def qualified(self):
        return f"{self.owner}::{self.symbol}" if self.owner else self.symbol

    def where(self, root=ROOT):
        rel = os.path.relpath(self.path, root) if self.path.startswith(root) else self.path
        return f"{rel}:{self.line}"

    def __repr__(self):
        return f"<Decl {self.qualified} {self.form} {self.where()}>"


class Literal:
    """A bare hex literal in code -- an address claimed with no constant name at all."""

    __slots__ = ("path", "line", "text", "value")

    def __init__(self, path, line, text, value):
        self.path, self.line, self.text, self.value = path, line, text, value

    def where(self, root=ROOT):
        rel = os.path.relpath(self.path, root) if self.path.startswith(root) else self.path
        return f"{rel}:{self.line}"


class Claims:
    """The answer to "who claims this address", and how much of it is proven."""

    __slots__ = (
        "address",
        "declarations",
        "aliases",
        "literals",
        "uses",
        "residue",
        "files_read",
        "universe",
    )

    def __init__(self, address):
        self.address = address
        self.declarations = []
        self.aliases = []
        self.literals = []
        self.uses = {}
        self.residue = []
        self.files_read = 0
        self.universe = 0

    @property
    def found_nothing(self):
        return not self.declarations and not self.literals

    @property
    def proven_unclaimed(self):
        """True only when nothing claims it and the resolver could evaluate everything; only this
        may be used to advise a deletion."""
        return self.files_read > 0 and self.found_nothing and not self.residue


def _element_count(expr):
    """How many elements a literal `[..]` / `&[..]` table has, or None if it is not one. The
    elements need not be numbers (`&[MapSeam { .. }, ..]`)."""
    expr = expr.strip()
    while expr.startswith("&"):
        expr = re.sub(r"^&\s*(?:mut\s+|'\w+\s+)?", "", expr).strip()
    if not (expr.startswith("[") and expr.endswith("]")):
        return None
    inner = expr[1:-1]
    repeat = _split_top(inner, [";"])
    if len(repeat) == 2:
        return None  # `[0u8; 32]` is a repeat expression, not a list
    return sum(1 for element in _split_top(inner, [","]) if element.strip())


def _split_top(text, separators):
    """Split on `separators` that are not inside (), [], <> or {}."""
    parts, depth, angle, start = [], 0, 0, 0
    i = 0
    while i < len(text):
        c = text[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif c == "<":
            angle += 1
        elif c == ">":
            angle = max(0, angle - 1)
        elif depth == 0 and angle == 0:
            for sep in separators:
                if text.startswith(sep, i):
                    parts.append(text[start:i])
                    i += len(sep)
                    start = i
                    break
            else:
                i += 1
                continue
            continue
        i += 1
    parts.append(text[start:])
    return parts


class Index:
    """Every address-valued declaration in `crates/`, resolved to numbers where possible."""

    def __init__(self):
        self.decls = []
        self.by_simple = {}
        self.by_qualified = {}
        self.aliases = {}  # alias name -> target path
        self.literals = []
        self.files_read = 0
        self.text = {}  # path -> comment/string-stripped source
        # `name -> (params, body)` for single-expression `const fn`s; `None` marks an ambiguous name.
        self.const_fns = {}
        # Type layout by simple name; a list because a name may be declared twice, and only
        # `len(..) == 1` is trusted.
        self.structs = {}  # name -> [(path, [(field_name, type_text), ..]), ..]
        self.enum_sizes = {}  # name -> [size_bytes, ..]  (fieldless #[repr(uN)] enums only)
        self.bitfield_inner = {}  # name -> [inner_type_text, ..]
        self.external_consts = {}  # "Type::CONST" -> {value, ..} (fromsoftware-rs macro consts)
        self._layout_cache = {}  # struct name -> resolved layout dict, or None if unresolvable

    # -- building ----------------------------------------------------------------------------

    @classmethod
    def build(cls, sources=None, root=None):
        index = cls()
        for path in rust_sources(root) if sources is None else sources:
            try:
                raw = open(path, encoding="utf-8", errors="replace").read()
            except OSError:
                continue
            index.files_read += 1
            text = code_only(raw)
            index.text[path] = text
            index._read_declarations(path, text)
            index._read_enums(path, text)
            index._read_uses(path, text)
            index._read_literals(path, text)
            index._read_type_defs(path, text)
            index._read_const_fns(path, text)
        index._read_external()
        index._resolve_all()
        return index

    def _read_external(self):
        """`fromsoftware-rs` sibling: type layout + macro-sourced consts, value source only (see
        `FROMSOFT_TYPE_ROOTS`)."""
        for root_dir in FROMSOFT_TYPE_ROOTS:
            if not os.path.isdir(root_dir):
                continue
            for path in rust_sources(root_dir):
                try:
                    raw = open(path, encoding="utf-8", errors="replace").read()
                except OSError:
                    continue
                text = code_only(raw)
                self._read_type_defs(path, text)
                self._read_solo_params(path, text)

    def _add(self, decl):
        self.decls.append(decl)
        self.by_simple.setdefault(decl.symbol, []).append(decl)
        if decl.owner:
            self.by_qualified.setdefault(decl.qualified, []).append(decl)

    def _read_const_fns(self, path, text):
        """Record every single-expression `const fn` as `name -> (params, body)`. A name with two
        different bodies is dropped: this resolver has no module scope to pick one."""
        for match in CONST_FN_HEAD.finditer(text):
            open_paren = match.end() - 1
            close_paren = _scan_balanced(text, open_paren, "(", ")")
            if close_paren is None:
                continue
            params = []
            for part in _split_top(text[open_paren + 1 : close_paren], [","]):
                part = part.strip()
                if not part or part.startswith("&") or part.split(":")[0].strip() == "self":
                    params = None
                    break
                params.append(part.split(":")[0].strip())
            if params is None:
                continue
            brace = text.find("{", close_paren)
            if brace < 0:
                continue
            end = _scan_balanced(text, brace, "{", "}")
            if end is None:
                continue
            body = text[brace + 1 : end].strip()
            if not body or ";" in body or "{" in body or "}" in body:
                continue
            if re.search(r"\b(?:let|if|match|loop|while|for|return|unsafe)\b", body):
                continue
            name = match.group(1)
            known = self.const_fns.get(name)
            if known is not None and known != (tuple(params), body):
                self.const_fns[name] = None  # ambiguous: two bodies under one name
                continue
            if known is None and name in self.const_fns:
                continue
            self.const_fns[name] = (tuple(params), body)

    def _inline_let_block(self, expr):
        """A `{ let a = ..; let b = ..; TAIL }` const block reduced to `TAIL` with `a`/`b` inlined.

        Sound only for irrefutable bindings evaluated once in order; a block with a branch,
        mutation or loop is left alone (e.g. `EMPTY_PROTECTOR_PARAM_IDS`, a wide `[i32; 4]`).
        """
        body = expr.strip()
        if not (body.startswith("{") and body.endswith("}")):
            return expr
        body = body[1:-1].strip()
        bindings = []
        while True:
            head = re.match(r"let\s+([A-Za-z_]\w*)\s*(?::[^=]+)?=\s*", body)
            if not head:
                break
            rest = body[head.end() :]
            parts = _split_top(rest, [";"])
            if len(parts) < 2:
                return expr
            bindings.append((head.group(1), parts[0].strip()))
            body = rest[len(parts[0]) + 1 :].strip()
        if not bindings or not body:
            return expr
        if re.search(r"\b(?:let|if|match|loop|while|for|return|unsafe|mut)\b", body):
            return expr
        for name, value in reversed(bindings):
            body = re.sub(
                r"(?<![\w.])" + re.escape(name) + r"(?![\w])", "(" + value + ")", body
            )
        return body

    def _reduce_indexing(self, expr, seen, scope):
        """`[a, b, c][1]` -> `b`. Only a plain integer-literal index is reduced."""
        for _ in range(CONST_FN_INLINE_DEPTH):
            # A named table first (`FOO[2]`, or `(FOO)[2]` after `let` inlining), only when the
            # name has exactly one declaration.
            named = re.search(
                r"\(?\s*((?:[A-Za-z_]\w*\s*::\s*)*[A-Za-z_]\w*)\s*\)?\s*\[\s*(\d+)\s*\]", expr
            )
            if named is not None:
                simple = named.group(1).split("::")[-1].strip()
                decls = self.by_simple.get(simple, [])
                table = decls[0].expr.strip() if len(decls) == 1 else None
                while table and table.startswith("&"):
                    table = table[1:].strip()
                if table and table.startswith("[") and table.endswith("]"):
                    elements = [e.strip() for e in _split_top(table[1:-1], [","])]
                    elements = [e for e in elements if e]
                    wanted = int(named.group(2))
                    if wanted < len(elements):
                        expr = (
                            expr[: named.start()]
                            + "("
                            + elements[wanted]
                            + ")"
                            + expr[named.end() :]
                        )
                        continue
            found = None
            for match in re.finditer(r"[\)\]]\s*\[\s*(\d+)\s*\]", expr):
                found = match
                break
            if found is None:
                return expr
            close = found.start()
            opener = "(" if expr[close] == ")" else "["
            closer = expr[close]
            depth, start = 0, None
            for i in range(close, -1, -1):
                if expr[i] == closer:
                    depth += 1
                elif expr[i] == opener:
                    depth -= 1
                    if depth == 0:
                        start = i
                        break
            if start is None:
                return expr
            elements = [e.strip() for e in _split_top(expr[start + 1 : close], [","])]
            elements = [e for e in elements if e]
            wanted = int(found.group(1))
            if wanted >= len(elements):
                return expr
            expr = expr[:start] + "(" + elements[wanted] + ")" + expr[found.end() :]
        return expr

    def _inline_const_fns(self, expr):
        """`expr` with every known single-expression `const fn` call substituted."""
        for _ in range(CONST_FN_INLINE_DEPTH):
            changed = False
            for match in re.finditer(r"(?<![\w.:])([A-Za-z_]\w*)\s*\(", expr):
                recorded = self.const_fns.get(match.group(1))
                if not recorded:
                    continue
                params, body = recorded
                open_paren = match.end() - 1
                close_paren = _scan_balanced(expr, open_paren, "(", ")")
                if close_paren is None:
                    continue
                args = [a.strip() for a in _split_top(expr[open_paren + 1 : close_paren], [","])]
                args = [a for a in args if a]
                if len(args) != len(params):
                    continue
                substituted = body
                for param, argument in zip(params, args):
                    substituted = re.sub(
                        r"(?<![\w.])" + re.escape(param) + r"(?![\w])",
                        "(" + argument + ")",
                        substituted,
                    )
                expr = expr[: match.start()] + "(" + substituted + ")" + expr[close_paren + 1 :]
                changed = True
                break
            if not changed:
                break
        return expr

    def _read_declarations(self, path, text):
        for match in DECLARATION_HEAD.finditer(text):
            scanned = _scan_declaration(text, match.end())
            if scanned is None:
                continue
            type_text, expr, _ = scanned
            # `start(1)`: the head pattern eats one leading boundary char, which may be the newline.
            line = text.count("\n", 0, match.start(1)) + 1
            self._add(Decl(path, line, match.group(2), None, match.group(1), type_text, expr))

    def _read_enums(self, path, text):
        for head in ENUM_HEAD.finditer(text):
            repr_type, name = head.group(1), head.group(2)
            body, close = self._enum_body(text, head.end() - 1)
            if body is None:
                continue
            previous = None
            for member in _split_top(body, [","]):
                member = member.strip()
                if not member or member.startswith("#"):
                    continue
                if "(" in member.split("=")[0] or "{" in member.split("=")[0]:
                    previous = None  # a payload variant has no discriminant
                    continue
                variant, _, expr = member.partition("=")
                variant = variant.strip()
                if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", variant):
                    continue
                offset = text.find(variant, head.end())
                line = text.count("\n", 0, offset) + 1 if offset >= 0 else 1
                decl = Decl(
                    path,
                    line,
                    variant,
                    name,
                    "enum-variant",
                    repr_type or "isize",
                    expr.strip() if expr.strip() else f"__IMPLICIT__{previous}",
                )
                self._add(decl)
                previous = decl.qualified

    @staticmethod
    def _enum_body(text, open_brace):
        depth = 0
        for i in range(open_brace, len(text)):
            if text[i] == "{":
                depth += 1
            elif text[i] == "}":
                depth -= 1
                if depth == 0:
                    return text[open_brace + 1 : i], open_brace
        return None, open_brace

    def _read_uses(self, path, text):
        for match in USE_LINE.finditer(text):
            body = match.group(1)
            prefix, _, braced = body.partition("{")
            if braced:
                prefix = prefix.strip()
                for item in _split_top(braced.rsplit("}", 1)[0], [","]):
                    self._alias(prefix + item.strip())
            else:
                self._alias(body)

    def _alias(self, item):
        item = " ".join(item.split())
        found = re.match(r"^([A-Za-z_][A-Za-z0-9_:\s]*?)\s+as\s+([A-Za-z_][A-Za-z0-9_]*)$", item)
        if not found:
            return
        target = found.group(1).replace(" ", "")
        self.aliases.setdefault(found.group(2), target)

    def _read_literals(self, path, text):
        for match in HEX_LITERAL.finditer(text):
            token = match.group(0)
            try:
                value = int(token.replace("_", ""), 16)
            except ValueError:
                continue
            line = text.count("\n", 0, match.start()) + 1
            self.literals.append(Literal(path, line, token, value))

    # -- type layout (structs/enums/bitfield wrappers), value source only ---------------------

    def _read_type_defs(self, path, text):
        self._read_structs(path, text)
        self._read_enum_sizes(path, text)
        self._read_bitfields(path, text)

    def _read_structs(self, path, text):
        """Named-field `#[repr(C)]` structs -> ordered `(field_name, type_text)` lists. Default
        repr has unspecified field order, so other structs are skipped."""
        for match in STRUCT_HEAD.finditer(text):
            attrs, name = match.group(1), match.group(2)
            if not REPR_C.search(attrs):
                continue
            open_index, kind = _skip_to_struct_open(text, match.end(2))
            if open_index is None or kind != "{":
                continue  # tuple/unit structs carry no named field to offset_of! against
            close_index = _scan_balanced(text, open_index, "{", "}")
            if close_index is None:
                continue
            fields = []
            for entry in _split_top(text[open_index + 1 : close_index], [","]):
                entry = entry.strip()
                if not entry:
                    continue
                found = FIELD_RE.match(entry)
                if found:
                    fields.append((found.group(1), found.group(2).strip()))
            if fields:
                self.structs.setdefault(name, []).append((path, fields))

    def _read_enum_sizes(self, path, text):
        """Fieldless `#[repr(uN)]` enums -> their discriminant's byte size (== its align)."""
        for head in ENUM_TYPE_HEAD.finditer(text):
            repr_type, name = head.group(1), head.group(2)
            body, _ = self._enum_body(text, head.end() - 1)
            if body is None:
                continue
            fieldless = True
            for member in _split_top(body, [","]):
                member = member.strip()
                if not member or member.startswith("#"):
                    continue
                head_part = member.split("=", 1)[0]
                if "(" in head_part or "{" in head_part:
                    fieldless = False
                    break
            if not fieldless:
                continue
            size_align = PRIMITIVE_SIZE_ALIGN.get(repr_type.strip().lower())
            if size_align is not None:
                self.enum_sizes.setdefault(name, []).append(size_align[0])

    def _read_bitfields(self, path, text):
        """`bitfield! { pub struct Name(u32); .. }` -> `Name`'s inner primitive type text."""
        for match in BITFIELD_MACRO.finditer(text):
            close_index = _scan_balanced(text, match.end() - 1, "{", "}")
            if close_index is None:
                continue
            body = text[match.end() : close_index]
            for found in BITFIELD_STRUCT_LINE.finditer(body):
                self.bitfield_inner.setdefault(found.group(1), []).append(found.group(2))

    def _read_solo_params(self, path, text):
        """`solo_params!( (Type, StructType, Index), .. )` -> `Type::INDEX = Index`."""
        for match in SOLO_PARAMS_CALL.finditer(text):
            close_index = _scan_balanced(text, match.end() - 1, "(", ")")
            if close_index is None:
                continue
            body = text[match.end() : close_index]
            for entry in _split_top(body, [","]):
                entry = entry.strip()
                if not entry:
                    continue
                found = SOLO_PARAM_TUPLE.match(entry)
                if not found:
                    continue
                type_name, index_expr = found.group(1), found.group(3)
                try:
                    value = int(index_expr.strip(), 0)
                except ValueError:
                    continue
                self.external_consts.setdefault(f"{type_name}::INDEX", set()).add(value)

    # -- type layout evaluation ----------------------------------------------------------------

    def _type_size_align(self, type_text, seen=None):
        """`(size, align)` in bytes for a Rust type text, or None if it cannot be computed."""
        seen = set() if seen is None else seen
        t = " ".join(type_text.split())
        if t.startswith("&"):
            return (8, 8)  # a reference is pointer-sized regardless of what it points at
        if t.startswith("*const ") or t.startswith("*mut "):
            return (8, 8)
        array = re.fullmatch(r"\[\s*(.+?)\s*;\s*(.+?)\s*\]", t)
        if array:
            element = self._type_size_align(array.group(1), seen)
            if element is None:
                return None
            try:
                count = int(array.group(2).strip(), 0)
            except ValueError:
                return None
            return (element[0] * count, element[1])
        last = t.split("::")[-1].split("<", 1)[0].strip()
        if not last:
            return None
        primitive = PRIMITIVE_SIZE_ALIGN.get(last)
        if primitive is not None:
            return primitive
        if last in seen:
            return None  # recursion guard; unreachable for valid by-value Rust layouts
        nested = seen | {last}
        layout = self._struct_layout(last, nested)
        if layout is not None:
            return (layout["size"], layout["align"])
        enum_size = self._enum_size(last)
        if enum_size is not None:
            return (enum_size, enum_size)
        inner = self._bitfield_inner_type(last)
        if inner is not None:
            return self._type_size_align(inner, nested)
        return None

    def _struct_layout(self, name, seen=None):
        """Sequential `#[repr(C)]` layout for `name`: `{size, align, offsets, field_types}`."""
        if name in self._layout_cache:
            return self._layout_cache[name]
        candidates = self.structs.get(name, [])
        if len(candidates) != 1:
            self._layout_cache[name] = None  # unknown, or declared >1 way -- ambiguous
            return None
        _, fields = candidates[0]
        seen = set() if seen is None else seen
        offset, max_align, offsets, field_types = 0, 1, {}, {}
        for field_name, field_type in fields:
            size_align = self._type_size_align(field_type, seen)
            if size_align is None:
                self._layout_cache[name] = None
                return None
            size, align = size_align
            offset = _round_up(offset, align)
            offsets[field_name] = offset
            field_types[field_name] = field_type
            offset += size
            max_align = max(max_align, align)
        result = {
            "size": _round_up(offset, max_align),
            "align": max_align,
            "offsets": offsets,
            "field_types": field_types,
        }
        self._layout_cache[name] = result
        return result

    def _enum_size(self, name):
        sizes = set(self.enum_sizes.get(name, []))
        return next(iter(sizes)) if len(sizes) == 1 else None

    def _bitfield_inner_type(self, name):
        inner = set(self.bitfield_inner.get(name, []))
        return next(iter(inner)) if len(inner) == 1 else None

    def _offset_of(self, struct_name, field_path):
        """Byte offset of `field_path` (dot-separated for nested fields) within `struct_name`."""
        current = self._struct_layout(struct_name.split("::")[-1])
        if current is None:
            return None
        total = 0
        fields = field_path.split(".")
        for i, field in enumerate(fields):
            if field not in current["offsets"]:
                return None
            total += current["offsets"][field]
            if i == len(fields) - 1:
                return total
            next_name = current["field_types"][field].split("::")[-1].split("<", 1)[0].strip()
            current = self._struct_layout(next_name)
            if current is None:
                return None
        return total

    # -- evaluation --------------------------------------------------------------------------

    def _resolve_all(self):
        for decl in self.decls:
            self.value_of(decl)

    def in_universe(self, decl):
        """Could this declaration hold an address at all? The residue is counted over these."""
        if decl.form == "enum-variant":
            return bool(re.fullmatch(INT_SCALAR, decl.type_text or ""))
        return bool(INT_TYPE.match(decl.type_text or ""))

    def value_of(self, decl, seen=None):
        """`decl`'s value(s), or None. `seen` is the ancestor path, popped on the way out, not a
        visited set (that would also reject siblings). Only successes are cached: a cycle-guard
        failure is a fact about one traversal.
        """
        if decl.value is not None or decl.band is not None:
            return decl.value
        seen = set() if seen is None else seen
        key = id(decl)
        if key in seen:
            return None
        seen.add(key)
        try:
            result = self._evaluate(decl.expr, seen, decl.path)
        finally:
            seen.discard(key)
        if result is None:
            return None
        decl.value, decl.band = result
        return decl.value

    def _evaluate(self, expr, seen, scope=None):
        """`(set_of_ints, list_of_(lo, hi))`, or None when the expression is not a number."""
        expr = expr.strip()
        if not expr:
            return None
        # Here, not in `_scalar`: a const block's tail is often a table.
        if expr.startswith("{"):
            expr = self._inline_let_block(expr).strip()
        if expr.startswith("__IMPLICIT__"):
            previous = expr[len("__IMPLICIT__") :]
            if previous == "None":
                return ({0}, [])
            earlier = self._lookup(previous, seen, scope)
            return (
                ({min(earlier) + 1}, [])
                if earlier and len(earlier) == 1
                else None
            )
        while expr.startswith("&"):
            expr = expr[1:].strip()
            expr = re.sub(r"^(?:mut|'\w+)\s+", "", expr).strip()
        # An array, slice or tuple: the union of every element.
        if (expr.startswith("[") and expr.endswith("]")) or (
            expr.startswith("(") and expr.endswith(")") and _split_top(expr[1:-1], [","])[1:]
        ):
            inner = expr[1:-1]
            # `[0u8; 32]`: the repeat count is not an address.
            repeat = _split_top(inner, [";"])
            if expr.startswith("[") and len(repeat) == 2:
                inner = repeat[0]
            values, bands, ok = set(), [], True
            for element in _split_top(inner, [","]):
                if not element.strip():
                    continue
                part = self._evaluate(element, seen, scope)
                if part is None:
                    ok = False
                    continue
                values |= part[0]
                bands += part[1]
            return (values, bands) if ok or values else None
        for sep, inclusive in (("..=", True), ("..", False)):
            halves = _split_top(expr, [sep])
            if len(halves) == 2 and halves[0].strip() and halves[1].strip():
                low = self._scalar(halves[0], seen, scope)
                high = self._scalar(halves[1], seen, scope)
                if low is None or high is None:
                    return None
                return (set(), [(low, high if inclusive else high - 1)])
        scalar = self._scalar(expr, seen, scope)
        return None if scalar is None else ({scalar}, [])

    LEN_CALL = re.compile(r"(?<![\w.])((?:[A-Za-z_]\w*::)*[A-Za-z_]\w*)\s*\.\s*len\s*\(\s*\)")

    def _scalar(self, expr, seen, scope=None):
        expr = expr.strip()
        # First, so an inlined helper's body can still hold a layout intrinsic.
        if "(" in expr:
            expr = self._inline_const_fns(expr)
        if "[" in expr:
            expr = self._reduce_indexing(expr, seen, scope)
        # Layout intrinsics become digits. A call that cannot be computed is left verbatim and
        # fails the arithmetic filter below.
        while True:
            found = OFFSET_OF_RE.search(expr)
            if not found:
                break
            value = self._offset_of(found.group(1), found.group(2))
            if value is None:
                break
            expr = expr[: found.start()] + str(value) + expr[found.end() :]
        while True:
            found = SIZE_OF_TURBOFISH.search(expr)
            if not found:
                break
            size_align = self._type_size_align(found.group(1))
            if size_align is None:
                break
            expr = expr[: found.start()] + str(size_align[0]) + expr[found.end() :]
        while True:
            found = ALIGN_OF_TURBOFISH.search(expr)
            if not found:
                break
            size_align = self._type_size_align(found.group(1))
            if size_align is None:
                break
            expr = expr[: found.start()] + str(size_align[1]) + expr[found.end() :]
        # `STARTING_CLASSES.len()` of a literal table.
        while True:
            found = self.LEN_CALL.search(expr)
            if not found:
                break
            table = self._table(found.group(1), scope)
            count = None if table is None else _element_count(table.expr)
            if count is None:
                return None
            expr = expr[: found.start()] + str(count) + expr[found.end() :]
        expr = re.sub(r"\s+as\s+[A-Za-z_][A-Za-z0-9_:]*", " ", expr)
        # Typed literal suffixes, `0x10usize` and `0x8007_007e_u32` alike.
        expr = re.sub(r"(?<=[0-9a-fA-F])_?(?:u|i)(?:8|16|32|64|128|size)\b", "", expr)
        substituted, offset = [], 0
        for match in IDENTIFIER.finditer(expr):
            name = match.group(0).replace(" ", "")
            if re.fullmatch(r"0[xXbBoO][0-9a-fA-F_]*", name):
                continue
            resolved = self._lookup(name, seen, scope)
            if resolved is None or len(resolved) != 1:
                return None
            substituted.append((match.start(), match.end(), str(next(iter(resolved)))))
        for start, end, replacement in reversed(substituted):
            expr = expr[:start] + replacement + expr[end:]
        # A multi-line expression is one expression; the filter rejects newlines.
        expr = " ".join(expr.split())
        if not ARITHMETIC_ONLY.fullmatch(expr):
            return None
        expr = re.sub(r"(?<![/])/(?![/])", "//", expr)
        # Rust's bitwise not `!` is Python's `~`.
        expr = expr.replace("!", "~")
        try:
            value = eval(expr, {"__builtins__": {}}, {})  # noqa: S307 - digits and operators only
        except Exception:
            return None
        return value if isinstance(value, int) else None

    def _table(self, name, scope):
        """The declaration a `NAME.len()` refers to, preferring the file that wrote it."""
        last = name.split("::")[-1]
        pool = self.by_simple.get(last, [])
        local = [decl for decl in pool if decl.path == scope]
        chosen = local or pool
        return chosen[0] if len(chosen) == 1 else None

    def _lookup(self, path, seen, scope=None):
        """A name at a use site -> its value(s). Aliases, module paths and enum variants alike.

        `scope` is the file the name was written in, consulted first: `BASE` is declared three
        times with three meanings, and is not ambiguous at the site that wrote it.
        """
        path = path.strip()
        if path in BUILTIN:
            return {BUILTIN[path]}
        segments = [s for s in path.split("::") if s]
        if not segments:
            return None
        # A declaration being evaluated is not a candidate for its own value: re-exports under the
        # same simple name (`GAME_MAN_SINGLETON_RVA = er_game_base::rva::GAME_MAN_SINGLETON_RVA`)
        # would otherwise resolve to themselves.
        def candidates(pool):
            return [decl for decl in pool if id(decl) not in seen]

        last = segments[-1]
        if len(segments) >= 2:
            qualified = "::".join(segments[-2:])
            pool = candidates(self.by_qualified.get(qualified, []))
            local = [decl for decl in pool if decl.path == scope]
            if local:
                return self._first_value(local, seen)
            if pool:
                return self._first_value(pool, seen)
        pool = candidates(self.by_simple.get(last, []))
        local = [decl for decl in pool if decl.path == scope]
        if local:
            return self._first_value(local, seen)
        if last in self.aliases and self.aliases[last] != path:
            through = self._lookup(self.aliases[last], seen, scope)
            if through is not None:
                return through
        if pool:
            return self._first_value(pool, seen)
        # Last resort, after every local declaration: a fromsoftware-rs macro const.
        if len(segments) >= 2:
            qualified = "::".join(segments[-2:])
            values = self.external_consts.get(qualified)
            if values is not None and len(values) == 1:
                return set(values)
        return None

    def _first_value(self, decls, seen):
        values = set()
        for decl in decls:
            got = self.value_of(decl, seen)
            if got is not None:
                values |= got
        # Two different values is ambiguous, and ambiguous is unresolved.
        return values if len(values) == 1 else None

    # -- querying ----------------------------------------------------------------------------

    def layout_derived(self, decl, seen=None):
        """Is this declaration built only from Rust type layout and integer literals? `seen` is
        the ancestor path, as in `value_of`."""
        seen = set() if seen is None else seen
        if id(decl) in seen:
            return False
        seen.add(id(decl))
        try:
            return self._layout_derived(decl, seen)
        finally:
            seen.discard(id(decl))

    def _layout_derived(self, decl, seen):
        decl_path = decl.path
        # A `{ use a::b; <layout expr> }` block: the imports are not terms of the value.
        stripped, removed = _strip_layout_calls(re.sub(r"\buse\s+[^;]*;", " ", decl.expr))
        names = [
            match.group(0).replace(" ", "")
            for match in IDENTIFIER.finditer(stripped)
            if match.group(0).replace(" ", "") not in BUILTIN
        ]
        # A bare literal or empty expression is not layout-derived; a forward of another layout
        # constant is.
        if not removed and not names:
            return False
        for name in names:
            pool = self.by_qualified.get(
                "::".join(name.split("::")[-2:]), []
            ) or self.by_simple.get(name.split("::")[-1], [])
            # Same-file first, never the declaration being judged (same-name re-exports).
            pool = [decl for decl in pool if id(decl) not in seen]
            local = [decl for decl in pool if decl.path == decl_path]
            targets = local or pool
            if not targets or not all(self.layout_derived(t, seen) for t in targets):
                return False
        return True

    def residue(self):
        """Declarations in the address-capable universe that could not be evaluated."""
        return [
            decl
            for decl in self.decls
            if self.in_universe(decl)
            and decl.value is None
            and decl.band is None
            and not self.layout_derived(decl)
        ]

    def universe_size(self):
        return sum(1 for decl in self.decls if self.in_universe(decl))

    def uses_of(self, symbol):
        """Every line in `crates/` code that mentions `symbol`, minus its own declarations."""
        declared = {(decl.path, decl.line) for decl in self.by_simple.get(symbol, [])}
        token = re.compile(r"\b" + re.escape(symbol) + r"\b")
        out = []
        for path, text in self.text.items():
            for match in token.finditer(text):
                line = text.count("\n", 0, match.start()) + 1
                if (path, line) in declared:
                    continue
                out.append((path, line))
        return out

    def claims(self, address):
        """Everything that claims `address`, and whether "nothing does" is proven. Both the RVA and
        the `0x140000000 +` VA spelling are looked for."""
        rva = address - IMAGE_BASE if address >= IMAGE_BASE else address
        wanted = {rva, rva + IMAGE_BASE}
        result = Claims(rva)
        result.files_read = self.files_read
        result.universe = self.universe_size()
        for decl in self.decls:
            hit = (decl.value or set()) & wanted
            in_band = any(
                low <= value <= high for (low, high) in (decl.band or []) for value in wanted
            )
            if hit or in_band:
                result.declarations.append(decl)
        claimed_names = {decl.symbol for decl in result.declarations}
        for alias, target in sorted(self.aliases.items()):
            if target.split("::")[-1] in claimed_names:
                result.aliases.append((alias, target))
        declared_at = {(decl.path, decl.line) for decl in result.declarations}
        for literal in self.literals:
            if literal.value in wanted and (literal.path, literal.line) not in declared_at:
                result.literals.append(literal)
        for symbol in sorted(claimed_names):
            result.uses[symbol] = self.uses_of(symbol)
        # Only declarations whose type can represent this address.
        result.residue = [
            decl
            for decl in self.residue()
            if any(_can_hold(decl.type_text, value) for value in wanted)
        ]
        return result


_CACHE = {}


def index(root=None):
    """The index for a tree, built once per process."""
    key = os.path.abspath(root or CRATES)
    if key not in _CACHE:
        _CACHE[key] = Index.build(root=key)
    return _CACHE[key]


def describe_claims(result, out=sys.stdout, indent="  "):
    """Print who claims the address, and say plainly which of the three answers this is."""
    pad = indent
    if result.declarations:
        print(f"{pad}0x{result.address:x} IS DECLARED, so the address carries a feature:", file=out)
        for decl in result.declarations:
            uses = result.uses.get(decl.symbol, [])
            print(
                f"{pad}  {decl.where()}  {decl.qualified}"
                f"  ({decl.form}, {len(uses)} use site(s) elsewhere)",
                file=out,
            )
        for alias, target in result.aliases:
            print(f"{pad}  ...also reachable as `{alias}` (use {target} as {alias})", file=out)
    if result.literals:
        print(
            f"{pad}0x{result.address:x} appears as a BARE LITERAL in code "
            f"({len(result.literals)} site(s)) -- an address claimed with no constant name:",
            file=out,
        )
        for literal in result.literals[:6]:
            print(f"{pad}  {literal.where()}  {literal.text}", file=out)
    if result.declarations or result.literals:
        return "CLAIMED"
    if result.proven_unclaimed:
        print(
            f"{pad}NOTHING in crates/ claims 0x{result.address:x}. PROVEN: all "
            f"{result.universe} address-capable declarations were evaluated and none is this "
            f"address,\n{pad}and no bare literal of it occurs in code.",
            file=out,
        )
        return "PROVEN-UNCLAIMED"
    print(
        f"{pad}NOT PROVEN. No declaration or literal for 0x{result.address:x} was FOUND, but "
        f"{len(result.residue)} of {result.universe} address-capable\n"
        f"{pad}declarations could not be evaluated, so one of them may be it. This is "
        f"\"I found no reference\", NOT\n{pad}\"there is no reference\" -- do not delete anything "
        f"on this evidence. Run:\n{pad}  python3 scripts/rva_symbols.py --residue "
        f"0x{result.address:x}",
        file=out,
    )
    if result.files_read == 0:
        print(
            f"{pad}...and the walk read ZERO files, so nothing above was searched at all.",
            file=out,
        )
    return "NOT-PROVEN"


# --------------------------------------------------------------------------------------------
# Selftest
# --------------------------------------------------------------------------------------------

# The spelling-only matcher this module replaces, frozen as a literal so the controls below prove
# each widening is load-bearing. Spelled out, never composed from the live patterns, or it would
# widen with them.
def legacy_names_the_address(rva, text):
    """The pre-2026-08-30 test, verbatim: a hex literal in a `const NAME: usize = ...;`."""
    return re.findall(rf"const [A-Z0-9_]+: *usize *= *0x{rva:x}\b", text, re.I)


ENUM_ONLY_SOURCE = """
#[repr(u32)]
pub enum MenuTraceRva {
    TaskEnqueue = 0x007a7b60,
    MenuJobWait = 0x00b0d400,
}
pub const TITLE_MENU_JOB_WAIT_RVA: usize = MenuTraceRva::MenuJobWait as usize;
"""


def selftest():
    import tempfile

    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r}, want {want!r}")

    def tree(files):
        scratch = tempfile.mkdtemp()
        for name, body in files.items():
            path = os.path.join(scratch, name)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            open(path, "w", encoding="utf-8").write(body)
        return Index.build(root=scratch)

    # An address declared only as an enum discriminant, which the old matcher cannot see.
    check(
        "the OLD matcher misses an enum-discriminant address (control is non-vacuous)",
        legacy_names_the_address(0xB0D400, ENUM_ONLY_SOURCE),
        [],
    )
    enum_index = tree({"crates/a/src/lib.rs": ENUM_ONLY_SOURCE})
    found = enum_index.claims(0xB0D400)
    check(
        "an enum discriminant IS found",
        sorted(d.qualified for d in found.declarations),
        ["MenuTraceRva::MenuJobWait", "TITLE_MENU_JOB_WAIT_RVA"],
    )
    check("...so the address is not unclaimed", found.proven_unclaimed, False)
    check("...and it is not merely 'found nothing'", found.found_nothing, False)

    forms = tree(
        {
            "crates/a/src/lib.rs": (
                "pub const PLAIN_RVA: usize = 0x111000;\n"
                "pub const VA_FORM_RVA: usize = 0x140222000;\n"
                "const DERIVED_RVA: usize = PLAIN_RVA + 0x10;\n"
                "pub const TABLE: [usize; 2] = [0x333000, 0x444000];\n"
                "pub const BAND: core::ops::Range<usize> = 0x555000..0x556000;\n"
                "#[repr(usize)] pub enum E { A = 0x666000, B, }\n"
                "static STATIC_RVA: u32 = 0x777000;\n"
            ),
            "crates/b/src/lib.rs": (
                "use crate::a::PLAIN_RVA as RENAMED;\n"
                "pub const VIA_ALIAS_RVA: usize = RENAMED;\n"
                "const THROUGH_MODULE: usize = a::VA_FORM_RVA;\n"
                "fn f() { let spec = HookSpec { rva: 0x888000 }; }\n"
            ),
        }
    )
    for label, address, want in (
        ("a plain literal const", 0x111000, True),
        ("an address written as a VA", 0x222000, True),
        ("a const derived by arithmetic from another", 0x111010, True),
        ("an element of a const array", 0x444000, True),
        ("an address inside a Range band", 0x555800, True),
        ("an enum discriminant", 0x666000, True),
        ("an IMPLICIT enum discriminant (previous + 1)", 0x666001, True),
        ("a static, not a const", 0x777000, True),
        ("a bare literal in a table field, with no constant name", 0x888000, True),
        ("an address nothing declares", 0x999000, False),
    ):
        got = forms.claims(address)
        check(label, bool(got.declarations or got.literals), want)

    check(
        "an alias is reported as another name for a claimed address",
        [a for a, _ in forms.claims(0x111000).aliases],
        ["RENAMED"],
    )
    check(
        "the VA spelling and the RVA spelling are the same address",
        bool(forms.claims(0x140222000).declarations),
        True,
    )

    clean = tree({"crates/a/src/lib.rs": "pub const ONLY_RVA: usize = 0x111000;\n"})
    check("a fully-resolved tree can PROVE an address unclaimed", clean.claims(0x999000).proven_unclaimed, True)

    murky = tree(
        {
            "crates/a/src/lib.rs": (
                "pub const ONLY_RVA: usize = 0x111000;\n"
                "pub const OPAQUE_RVA: usize = some_fn(SOMETHING_ELSE);\n"
            )
        }
    )
    unknown = murky.claims(0x999000)
    check("an unresolvable declaration is residue", len(unknown.residue), 1)
    check("...so the address is NOT proven unclaimed", unknown.proven_unclaimed, False)
    check("...even though nothing was found", unknown.found_nothing, True)

    strings = tree(
        {
            "crates/a/src/lib.rs": (
                "pub const ONLY_RVA: usize = 0x111000;\n"
                'pub const NAME: &str = concat!("a", "b");\n'
            )
        }
    )
    check("a &str const is outside the address universe", strings.claims(0x999000).proven_unclaimed, True)

    empty = tree({})
    check("a walk that read no files cannot prove anything", empty.claims(0x111000).proven_unclaimed, False)

    prose = tree(
        {
            "crates/a/src/lib.rs": (
                "pub const ONLY_RVA: usize = 0x111000;\n"
                "/// the collision shape (`0x6156c0`, `0x7ad710`) bit us once\n"
                'const NOTE: &str = "0x7ad710";\n'
            )
        }
    )
    check("a doc comment does not claim an address", prose.claims(0x7AD710).proven_unclaimed, True)

    # A name declared in the using file resolves there; one only two other files declare,
    # differently, does not.
    ambiguous = tree(
        {
            "crates/a/src/lib.rs": "pub const DUP: usize = 0x1000;\n",
            "crates/b/src/lib.rs": "pub const DUP: usize = 0x2000;\n",
            "crates/c/src/lib.rs": "const X: usize = DUP + 1;\n",
        }
    )
    check(
        "a name two other files declare differently does not resolve",
        [d.symbol for d in ambiguous.claims(0x999000).residue],
        ["X"],
    )
    scoped = tree(
        {
            "crates/a/src/lib.rs": "pub const DUP: usize = 0x1000;\nconst X: usize = DUP + 1;\n",
            "crates/b/src/lib.rs": "pub const DUP: usize = 0x2000;\n",
        }
    )
    check(
        "...while the file that declares it resolves its own",
        bool(scoped.claims(0x1001).declarations),
        True,
    )

    live = index()
    check("the real walk reads a tree", live.files_read > 200, True)
    check("the real universe is populated", live.universe_size() > 500, True)
    # `TITLE_MENU_JOB_WAIT_RVA` on 2.7.2.0 (1.16.2 0xb0d400): an enum discriminant reached through
    # an `as usize` alias, and an element of `DETOUR_ALLOWLIST`.
    real = live.claims(0xB0EFD0)
    check(
        "0xb0efd0 is claimed in the real tree (the case the old matcher called unclaimed)",
        sorted({d.qualified for d in real.declarations}),
        ["DETOUR_ALLOWLIST", "MenuTraceRva::MenuJobWait", "TITLE_MENU_JOB_WAIT_RVA"],
    )
    check("...and it has live use sites", sum(len(u) for u in real.uses.values()) > 0, True)

    # The four wide declarations that blocked `proven_unclaimed` on 2026-08-30. Expected values
    # are hand-derived, never taken from this resolver:
    #   * SP_EFFECT_PARAM_INDEX -- `solo_params!` in fromsoftware-rs's `solo_param_repository.rs`
    #     lists `(SpEffectParam, SP_EFFECT_PARAM_ST, 15)`: row 15, read by source inspection.
    #   * CHR_ASM_UNKD4_OFFSET / CHR_ASM_UNKD8_OFFSET -- `chr_asm_layout.rs` names +0xd4/+0xd8
    #     from the ctor's `movq $-1,0xd4(%rsi)` (deobf 0x1403be208).
    #   * CHR_ASM_ENTRY_COUNT -- the same file's `CHR_ASM_EQUIPMENT_ENTRY_COUNT` is independently
    #     pinned to 22 by the ctor's `mov $0x16,%ecx` (deobf 0x1403be213), and 0x16 == 22.
    frozen_values = {
        "SP_EFFECT_PARAM_INDEX": 15,
        "CHR_ASM_UNKD4_OFFSET": 0xD4,
        "CHR_ASM_UNKD8_OFFSET": 0xD8,
        "CHR_ASM_ENTRY_COUNT": 22,
    }
    for name, expected in frozen_values.items():
        decls = live.by_simple.get(name, [])
        check(f"{name} is declared exactly once in the real tree", len(decls), 1)
        if len(decls) == 1:
            check(f"{name} EVALUATES to its real (frozen) value", decls[0].value, {expected})

    check(
        "an undeclared .text-scale address is now PROVEN unclaimed on the real tree",
        live.claims(0x6F6F6F6F).proven_unclaimed,
        True,
    )
    # An address resolved only through offset_of!/size_of! evaluation stays claimed.
    unkd4_claims = live.claims(0xD4)
    check(
        "...while an address claimed through the NEW offset_of!-evaluation path stays CLAIMED",
        any(d.qualified == "CHR_ASM_UNKD4_OFFSET" for d in unkd4_claims.declarations),
        True,
    )
    check("...so THAT address is not proven unclaimed", unkd4_claims.proven_unclaimed, False)

    # The same mechanism on a fixture independent of fromsoftware-rs: offset_of! through a nested
    # #[repr(C)] struct, a bitfield-newtype array and a fieldless #[repr(u32)] enum. Offsets are
    # hand-computed C layout:
    #   unk0:i32 @0 (+4) -> style:u32(enum) @4, slots:[u32;3] @8(+12)=Equip size 16 -> equip @4
    #   (+16=20) -> handles:[Handle(bitfield u32);5] @20(+20=40) -> ids:[i32;5] @40(+20=60) ->
    #   unkd4:u32 @60. So IDS_OFFSET=40 (0x28), UNKD4_OFFSET=40+5*4=60 (0x3c).
    layout_fixture = tree(
        {
            "crates/a/src/lib.rs": (
                "#[repr(u32)]\n"
                "pub enum ArmStyle { EmptyHanded = 0, OneHanded = 1 }\n"
                "#[repr(C)]\n"
                "pub struct Equip {\n"
                "    pub style: ArmStyle,\n"
                "    pub slots: [u32; 3],\n"
                "}\n"
                "bitfield! {\n"
                "    pub struct Handle(u32);\n"
                "    impl Debug;\n"
                "    pub index, _: 15, 0;\n"
                "}\n"
                "#[repr(C)]\n"
                "pub struct Asm {\n"
                "    unk0: i32,\n"
                "    pub equip: Equip,\n"
                "    pub handles: [Handle; 5],\n"
                "    pub ids: [i32; 5],\n"
                "    unkd4: u32,\n"
                "}\n"
                "pub const IDS_OFFSET: usize = core::mem::offset_of!(Asm, ids);\n"
                "pub const UNKD4_OFFSET: usize = IDS_OFFSET"
                " + 5 * core::mem::size_of::<i32>();\n"
            )
        }
    )
    check(
        "offset_of! through struct/array/bitfield/enum chain EVALUATES on a fixture",
        layout_fixture.claims(0x28).proven_unclaimed,  # 40 decimal
        False,
    )
    check(
        "...to the hand-computed offset, not a guess",
        {d.qualified for d in layout_fixture.claims(0x28).declarations},
        {"IDS_OFFSET"},
    )
    check(
        "...and the arithmetic built on it (offset + count * size_of) is ALSO evaluated",
        {d.qualified for d in layout_fixture.claims(0x3C).declarations},  # 60 decimal
        {"UNKD4_OFFSET"},
    )

    # `solo_params!` is read only from the sibling checkout, so `_read_solo_params` is driven
    # directly here.
    solo_probe = Index()
    solo_probe._read_solo_params(
        "<fixture>",
        "solo_params!(\n    (Alpha, ALPHA_ST, 3),\n    (Beta, BETA_ST, 7),\n);\n",
    )
    check(
        "solo_params! tuple -> Type::INDEX, read from the macro invocation's own arguments",
        solo_probe.external_consts.get("Alpha::INDEX"),
        {3},
    )
    check(
        "...every row in the same invocation, not just the first",
        solo_probe.external_consts.get("Beta::INDEX"),
        {7},
    )

    for failure in failures:
        print(f"rva_symbols selftest FAILED -- {failure}", file=sys.stderr)
    if failures:
        return 1
    print(
        f"rva_symbols selftest: OK ({live.files_read} sources, {len(live.decls)} declarations, "
        f"{live.universe_size()} address-capable, {len(live.residue())} unresolved)"
    )
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("address", nargs="*", help="an RVA or VA, e.g. 0xb0d400 or 0x140b0d400")
    parser.add_argument("--residue", action="store_true", help="list what could not be evaluated")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    if args.selftest:
        return selftest()
    live = index()
    if args.residue:
        # With an address, only declarations wide enough to hold it.
        if args.address:
            for text in args.address:
                value = int(text, 16 if text.lower().startswith("0x") else 0)
                residue = live.claims(value).residue
                print(
                    f"\n0x{value:x}: {len(residue)} of {live.universe_size()} address-capable "
                    f"declaration(s) could not be evaluated AND could hold this address."
                )
                for decl in residue:
                    print(
                        f"  {decl.where()}  {decl.qualified}: {decl.type_text} = "
                        f"{' '.join(decl.expr.split())[:70]}"
                    )
            return 0
        residue = live.residue()
        print(
            f"{len(residue)} of {live.universe_size()} address-capable declaration(s) could not be "
            f"evaluated at all.\nWhile this is non-empty, no address can be PROVEN unclaimed. Pass "
            f"an address as well to see\nonly the ones wide enough to hold it, which is a much "
            f"shorter list."
        )
        for decl in residue:
            print(
                f"  {decl.where()}  {decl.qualified}: {decl.type_text} = "
                f"{' '.join(decl.expr.split())[:70]}"
            )
        return 0
    if not args.address:
        parser.error("give an address, or --residue / --selftest")
    for text in args.address:
        value = int(text, 16 if text.lower().startswith("0x") else 0)
        print(f"\n0x{value:x}:")
        describe_claims(live.claims(value))
    return 0


if __name__ == "__main__":
    sys.exit(main())
