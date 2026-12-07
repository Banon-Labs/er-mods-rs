#!/usr/bin/env python3
"""Compare one function across two de-Arxan'd ELDEN RING images: its shape, its body, its fields.

    uv run --with capstone python3 scripts/compare-fn-shape.py 0x140604630:0x140605930 ...
    uv run --with capstone python3 scripts/compare-fn-shape.py --a eldenring-deobf.bin \
        --b eldenring-deobf-1.17.2.bin --show 0x1406c7000:0x1406c8300
    python3 scripts/compare-fn-shape.py --diff --b eldenring-deobf-1.17.bin 0x140af7cf0:0x140af9000
    python3 scripts/compare-fn-shape.py --drift --b eldenring-deobf-1.17.bin \
        --pair 0x14025f5f0:24 0x14025f5d0:24 --base rcx
    python3 scripts/compare-fn-shape.py --selftest

Each pair is `<va in image A>:<va in image B>`. Defaults: A is the 1.16.2 image
(`eldenring-deobf.bin`, the one the named Ghidra dump on :8765 matches at shift 0), B is the
installed 2.7.2.0 image (`eldenring-deobf-1.17.2.bin`); `--b eldenring-deobf-1.17.bin` is 1.17.0.
Both are flat images (file offset == rva) in the main checkout; override the directory with
`ER_DEOBF_DIR`. capstone provisions itself through `uv run --with capstone` when it is missing.

Extents. A function is decoded over its declared extent from `scripts/function_extent.py` (the
image's own `.pdata`, chained chunks merged) when the address begins one, so Arxan residue past the
end is never compared.

Three modes:

* Shape (default). A leaf with no entry is decoded up to the first `ret`/`jmp` followed by `int3`
  padding, capped at --max. Normalised shape per instruction: mnemonic plus operands with every
  immediate, displacement and branch target replaced by `#`, which is what survives a patch moving
  code and data. `SAME n/n` means every decoded instruction has the same shape; anything else names
  the first differing index. Displacements on non-RIP memory operands (struct offsets) are kept in
  a second, stricter comparison, because a struct offset that moved is exactly the kind of change
  that makes a call with a hand-built argument wrong; `offsets SAME` means those agree too. A shape
  match is evidence that the two are the same function, not proof that every callee is the same
  callee. `--show` prints both listings side by side for reading.
* `--diff` (was diff-function-bodies-1162-1170.py): an instruction-level diff of the two bodies,
  for the question after a shape verdict -- what actually changed inside. Instructions are aligned
  with `difflib.SequenceMatcher` over a key that masks only what must move between builds
  (`rip`-relative displacements -> `[rip+*]`, branch/call targets -> `<target>`); register-base
  displacements and immediates are compared literally, because those are the changes worth seeing.
  The printed text is the raw disassembly; a call/jmp target that begins a `.pdata` function is
  marked. An address that begins no declared function needs `--bytes N` (a fixed window, said so in
  the header) or `--gap` (the leaf's decoded extent, `function_extent.body_end`). `--context N`
  keeps N identical lines around a change; `--full` prints them all.
* `--drift` (was pair-object-field-drift.py): aligns the bodies over mnemonic + operand shape with
  every literal masked, so instruction k in A and instruction k in B are the same access to the
  same field wherever the code did not change, and any displacement difference on an aligned pair
  is that field moving -- by exactly that much. Inserted, deleted and replaced instructions are
  listed. `--base` restricts reported displacements to memory operands on the named register(s)
  ("only accesses through `this`"); frame and rip bases are never fields. Lengths come from
  `--pair VA:LEN VA:LEN` (an operator-supplied window, as the deleted tool took) or, for a plain
  `A:B` pair, from the extents.
"""
import argparse
import difflib
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import function_extent  # noqa: E402 - repo-local, and the sys.path line above is what makes it work

IMAGE_BASE = 0x140000000
REPO = Path(__file__).resolve().parent.parent
# Frame and instruction-pointer bases are never game-object fields.
NON_FIELD_BASES = ("rip", "rsp", "rbp", "esp", "ebp")
# GetScadutreeBlessing: the one 1.16.2 -> 1.17 field move established independently of the drift
# alignment (the deleted 1.16.2 -> 1.17 carry's KNOWN_MAPPINGS carried the same pair as ground
# truth), so it is the selftest's positive control. 1.16.2 and 1.17.0 addresses.
DRIFT_SELFTEST_PAIR = (0x14025F5F0, 24, 0x14025F5D0, 24)
DRIFT_SELFTEST_EXPECTED = {0xAB5: 0xABD, 0xAB4: 0xABC, 0xFC: 0xFC}


def capstone():
    try:
        import capstone as cs  # noqa: PLC0415
    except ImportError:
        if os.environ.get("_CFS_BOOT") == "1":
            raise SystemExit("capstone unavailable even under `uv run --with capstone`")
        os.environ["_CFS_BOOT"] = "1"
        os.execvp("uv", ["uv", "run", "--with", "capstone", "python3", *sys.argv])
    return cs


def image_dir():
    env = os.environ.get("ER_DEOBF_DIR")
    if env:
        return Path(env)
    for candidate in (REPO, *REPO.parents):
        if (candidate / "eldenring-deobf-1.17.2.bin").exists():
            return candidate
    sys.exit("no eldenring-deobf-1.17.2.bin above this checkout; set ER_DEOBF_DIR")


def extent(blob, va):
    """End va of the declared function (chunk run merged) that begins exactly at `va`, or None."""
    extents, _starts, _spans = function_extent.declared_functions(blob)
    end = extents.get(va - IMAGE_BASE)
    return IMAGE_BASE + end if end is not None else None


# --------------------------------------------------------------------------------------------
# shape
# --------------------------------------------------------------------------------------------


def decode(cs, blob, va, limit, end=None):
    """Instructions from `va` up to `end` (the .pdata extent) when known, else up to the first
    ret/jmp followed by int3 padding."""
    off = va - IMAGE_BASE
    window = blob[off: (end - IMAGE_BASE) if end else off + limit * 16]
    out = []
    for insn in cs.disasm(window, va):
        out.append(insn)
        if len(out) >= limit:
            break
        if end is None and insn.mnemonic in ("ret", "jmp", "int3"):
            nxt = off + (insn.address - va) + insn.size
            if blob[nxt: nxt + 1] in (b"\xcc", b""):
                break
    return out


HEX = re.compile(r"0x[0-9a-f]+")


def shape(insn):
    return insn.mnemonic + " " + HEX.sub("#", insn.op_str)


def strict(insn):
    """Shape, but keeping non-RIP memory displacements (struct offsets) and small immediates."""
    text = insn.op_str
    if insn.mnemonic.startswith("j") or insn.mnemonic == "call" or "rip" in text:
        return shape(insn)
    return insn.mnemonic + " " + text


def compare(cs, a_blob, b_blob, a_va, b_va, limit, a_end=None, b_end=None):
    a = decode(cs, a_blob, a_va, limit, a_end)
    b = decode(cs, b_blob, b_va, limit, b_end)
    n = min(len(a), len(b))
    first_shape = next((i for i in range(n) if shape(a[i]) != shape(b[i])), None)
    first_strict = next((i for i in range(n) if strict(a[i]) != strict(b[i])), None)
    return a, b, n, first_shape, first_strict


def shape_pair(cs, a_blob, b_blob, a_va, b_va, args):
    a_end, b_end = extent(a_blob, a_va), extent(b_blob, b_va)
    a, b, n, fs, fx = compare(cs, a_blob, b_blob, a_va, b_va, args.max, a_end, b_end)
    raw = a_blob[a_va - IMAGE_BASE: a_va - IMAGE_BASE + 16] == \
        b_blob[b_va - IMAGE_BASE: b_va - IMAGE_BASE + 16]
    verdict = "SAME %d/%d" % (n, n) if fs is None and len(a) == len(b) else (
        "SAME-PREFIX %d (lengths %d vs %d)" % (n, len(a), len(b)) if fs is None
        else "DIFFERS at %d of %d/%d" % (fs, len(a), len(b)))
    offs = "offsets SAME" if fx is None else "offsets differ at %d" % fx
    body = "whole .pdata body" if a_end and b_end else "no .pdata entry, decoded to ret"
    print("%s -> %s  %s, %s, first16 %s, %s" % (
        hex(a_va), hex(b_va), verdict, offs, "equal" if raw else "differ", body))
    if args.show:
        for i in range(max(len(a), len(b))):
            la = "%x %s %s" % (a[i].address, a[i].mnemonic, a[i].op_str) if i < len(a) else ""
            lb = "%x %s %s" % (b[i].address, b[i].mnemonic, b[i].op_str) if i < len(b) else ""
            mark = " " if i < n and strict(a[i]) == strict(b[i]) else "*"
            print("  %s %-60s | %s" % (mark, la, lb))
    return fs is not None or (fx is not None and fx < n)


# --------------------------------------------------------------------------------------------
# --diff
# --------------------------------------------------------------------------------------------

_RIP = re.compile(r"\[rip \+ (0x[0-9a-f]+|\d+)\]")
_HEXNUM = re.compile(r"^0x[0-9a-f]+$")
_BRANCHY = {
    "call", "jmp", "je", "jne", "jz", "jnz", "ja", "jae", "jb", "jbe", "jg", "jge", "jl", "jle",
    "js", "jns", "jo", "jno", "jp", "jnp", "jecxz", "jrcxz", "loop", "loope", "loopne",
}


def norm(insn) -> str:
    """Alignment key: mask what must move between builds, keep what must not."""
    op = _RIP.sub("[rip+*]", insn.op_str)
    if insn.mnemonic in _BRANCHY and _HEXNUM.match(op.strip()):
        op = "<target>"
    return f"{insn.mnemonic} {op}"


def decode_window(cs, blob, va, length):
    """Every instruction in an operator-supplied `length`-byte window at `va` (`--bytes`, `VA:LEN`)."""
    rva = va - IMAGE_BASE
    return list(cs.disasm(blob[rva : rva + length], va))


def decode_body(cs, blob, va, name, nbytes=None, gap=False):
    """`(instructions, how)` over the declared extent, a forced window, or a decoded leaf end."""
    if nbytes is not None:
        return decode_window(cs, blob, va, nbytes), f"window {nbytes:#x} bytes (forced)"
    rva = va - IMAGE_BASE
    end = extent(blob, va)
    how = None
    if end is not None:
        how = f".pdata extent {end - va:#x} bytes"
    elif gap:
        # A leaf or a linker thunk carries no unwind record, so its end is DECODED by the shared
        # `leaf_extent` watermark rule (via `function_extent.body_end`), not "the next `.pdata`
        # start": that walks through inter-function padding whose bytes differ between builds.
        end_rva = function_extent.body_end(blob, va)
        if end_rva is None:
            raise SystemExit(
                f"{va:#x} has no .pdata record in {name} and no decodable leaf end either -- pass "
                "--bytes N if you want a fixed window, and read the result knowing it may cross a "
                "function boundary"
            )
        end = IMAGE_BASE + end_rva
        how = f"decoded leaf extent, {end - va:#x} bytes"
    else:
        raise SystemExit(
            f"{va:#x} is not a .pdata function entry in {name}; "
            "pass --bytes N, or --gap to decode the leaf's own extent"
        )
    body = blob[rva : end - IMAGE_BASE]
    return list(cs.disasm(body, va)), how


def diff_pair(cs, a_blob, b_blob, a_va, b_va, args):
    a_name, b_name = args.a, args.b
    ins_a, how_a = decode_body(cs, a_blob, a_va, a_name, args.bytes, args.gap)
    ins_b, how_b = decode_body(cs, b_blob, b_va, b_name, args.bytes, args.gap)
    starts_a = function_extent.declared_functions(a_blob)[1]
    starts_b = function_extent.declared_functions(b_blob)[1]

    def render(starts, insn):
        mark = ""
        if insn.mnemonic in ("call", "jmp") and _HEXNUM.match(insn.op_str.strip()):
            if int(insn.op_str.strip(), 16) - IMAGE_BASE in starts:
                mark = "  -> .pdata fn"
        return f"{insn.address:#012x}  {insn.mnemonic:<7} {insn.op_str}{mark}"

    print(f"A {a_name} {a_va:#x}  {how_a}  {len(ins_a)} instructions")
    print(f"B {b_name} {b_va:#x}  {how_b}  {len(ins_b)} instructions")
    sm = difflib.SequenceMatcher(a=[norm(i) for i in ins_a], b=[norm(i) for i in ins_b], autojunk=False)
    ops = sm.get_opcodes()
    changed = sum(1 for tag, *_ in ops if tag != "equal")
    print(f"alignment: {sm.ratio():.4f} similarity, {changed} differing region(s)")
    if changed == 0:
        print("NO DIFFERENCE under the alignment key (rip-displacements and branch targets masked)")
        return False
    print()
    context, quiet = args.context, not args.full
    for index, (tag, i1, i2, j1, j2) in enumerate(ops):
        if tag == "equal":
            if quiet:
                span = i2 - i1
                head = ops[index - 1][0] if index else None
                tail = ops[index + 1][0] if index + 1 < len(ops) else None
                if span > 2 * context and (head or tail):
                    for insn in ins_a[i1 : i1 + context]:
                        print("   " + render(starts_a, insn))
                    print(f"   ... {span - 2 * context} identical instructions ...")
                    for insn in ins_a[i2 - context : i2]:
                        print("   " + render(starts_a, insn))
                    continue
                if span > 2 * context:
                    continue
            for insn in ins_a[i1:i2]:
                print("   " + render(starts_a, insn))
            continue
        print(f"  --- {tag.upper()} ---")
        for insn in ins_a[i1:i2]:
            print("-A " + render(starts_a, insn))
        for insn in ins_b[j1:j2]:
            print("+B " + render(starts_b, insn))
    return False


# --------------------------------------------------------------------------------------------
# --drift
# --------------------------------------------------------------------------------------------


def field_disps(cs, insn, bases):
    """`(base_register, displacement)` for each memory operand that could be an object field."""
    out = []
    for op in insn.operands:
        if op.type != cs.x86.X86_OP_MEM or op.mem.base == 0:
            continue
        name = insn.reg_name(op.mem.base)
        if name in NON_FIELD_BASES:
            continue
        if bases and name not in bases:
            continue
        out.append((name, op.mem.disp))
    return out


def drift(cs, md, a, b, bases, label, a_va, b_va, quiet=False):
    """Align two instruction lists; return `(pairs, inserts, deletes, replaces)`."""
    opcodes = difflib.SequenceMatcher(a=[shape(i) for i in a], b=[shape(i) for i in b],
                                      autojunk=False).get_opcodes()
    pairs, inserts, deletes, replaces = [], [], [], []
    for tag, i1, i2, j1, j2 in opcodes:
        if tag == "equal":
            for k in range(i2 - i1):
                ia, ib = a[i1 + k], b[j1 + k]
                da, db = field_disps(cs, ia, bases), field_disps(cs, ib, bases)
                if len(da) != len(db):
                    continue
                for (ra, va), (rb, vb) in zip(da, db):
                    if ra == rb:
                        pairs.append((va, vb, ia.address, ib.address, f"{ia.mnemonic} {ia.op_str}"))
        elif tag == "insert":
            inserts += [(b[k].address, f"{b[k].mnemonic} {b[k].op_str}") for k in range(j1, j2)]
        elif tag == "delete":
            deletes += [(a[k].address, f"{a[k].mnemonic} {a[k].op_str}") for k in range(i1, i2)]
        else:
            replaces.append((
                [f"{a[k].mnemonic} {a[k].op_str}" for k in range(i1, i2)],
                [f"{b[k].mnemonic} {b[k].op_str}" for k in range(j1, j2)],
            ))
    if not quiet:
        equal = sum(i2 - i1 for t, i1, i2, _, _ in opcodes if t == "equal")
        print(f"=== {label}  A {a_va:#x} ({len(a)} insn)  B {b_va:#x} ({len(b)} insn)")
        print(f"    aligned-identical instructions: {equal}")
        for addr, text in inserts:
            print(f"    INSERTED IN B   {addr:#x}  {text}")
        for addr, text in deletes:
            print(f"    ABSENT FROM B   {addr:#x}  {text}")
        for old, new in replaces:
            print(f"    REPLACED  A: {old}")
            print(f"              B: {new}")
        moved = sorted({(o, n) for o, n, _, _, _ in pairs if o != n})
        held = sorted({o for o, n, _, _, _ in pairs if o == n})
        print(f"    HELD  ({len(held)}): {', '.join(hex(v) for v in held)}")
        print(f"    MOVED ({len(moved)}): {', '.join(f'{o:#x}->{n:#x} (+{n - o:#x})' for o, n in moved)}")
    return pairs, inserts, deletes, replaces


def drift_bodies(md, a_blob, b_blob, a_spec, b_spec, args):
    """Instruction lists for `--drift`: `(va, length)` windows when given, else the extents."""
    def one(blob, spec, name):
        va, length = spec
        if length is not None:
            return decode_window(md, blob, va, length)
        return decode_body(md, blob, va, name)[0]
    return one(a_blob, a_spec, args.a), one(b_blob, b_spec, args.b)


def parse_len_pair(text):
    addr, _, length = text.partition(":")
    return int(addr, 16), int(length, 0)


def selftest(args):
    cs = capstone()
    md = cs.Cs(cs.CS_ARCH_X86, cs.CS_MODE_64)
    md.detail = True
    # Shape: mov eax,[rsi+0xa4]; mov [rbp-0x44],eax; ret ; int3
    body = bytes.fromhex("8b86a4000000" "8945bc" "c3" "cc")
    moved = bytes.fromhex("8b86a8000000" "8945bc" "c3" "cc")
    blob_a = bytes(0x10) + body
    blob_b = bytes(0x10) + moved
    a, b, n, fs, fx = compare(md, blob_a, blob_b, IMAGE_BASE + 0x10, IMAGE_BASE + 0x10, 50)
    assert n == 3 and fs is None, (n, fs)
    assert fx == 0, "a moved struct offset must show in the strict comparison"
    a, b, n, fs, fx = compare(md, blob_a, blob_a, IMAGE_BASE + 0x10, IMAGE_BASE + 0x10, 50)
    assert fs is None and fx is None
    print("selftest: shape ok")

    # --diff alignment key: rip-relative displacements are masked (code moved), register
    # displacements are not; branch targets are masked, immediates are not.
    def only(hexbytes):
        return next(iter(md.disasm(bytes.fromhex(hexbytes), IMAGE_BASE)))
    assert norm(only("488B0D11111111")) == norm(only("488B0D22222222"))
    assert norm(only("8B81B50A0000")) != norm(only("8B81BD0A0000")), "a moved FIELD must not be masked"
    assert norm(only("E80B000000")) == norm(only("E816000000")) == "call <target>"
    assert norm(only("83F901")) != norm(only("83F902")), "an immediate change must survive the key"
    print("selftest: --diff key ok")

    # --drift on the same synthetic pair: the struct offset moved 0xa4 -> 0xa8 through rsi.
    ins_a = list(md.disasm(body, IMAGE_BASE))
    ins_b = list(md.disasm(moved, IMAGE_BASE))
    pairs, _, _, _ = drift(cs, md, ins_a, ins_b, ("rsi",), "synthetic", IMAGE_BASE, IMAGE_BASE, quiet=True)
    assert {(o, n_) for o, n_, *_ in pairs} == {(0xA4, 0xA8)}, pairs
    print("selftest: --drift synthetic ok")

    # The image-backed positive control needs 1.16.2 and 1.17.0 side by side.
    d = image_dir()
    a_path, b_path = d / "eldenring-deobf.bin", d / "eldenring-deobf-1.17.bin"
    if not (a_path.exists() and b_path.exists()):
        print("selftest: --drift GetScadutreeBlessing SKIPPED (1.16.2 or 1.17.0 image absent)")
        return 0
    rva16, len16, rva17, len17 = DRIFT_SELFTEST_PAIR
    a = decode_window(md, a_path.read_bytes(), rva16, len16)
    b = decode_window(md, b_path.read_bytes(), rva17, len17)
    pairs, _, _, _ = drift(cs, md, a, b, ("rcx",), "selftest", rva16, rva17, quiet=True)
    seen = {old: new for old, new, _, _, _ in pairs}
    missing = {k: v for k, v in DRIFT_SELFTEST_EXPECTED.items() if seen.get(k) != v}
    if missing:
        print(f"SELFTEST FAILED: GetScadutreeBlessing did not reproduce {missing}; measured {seen}")
        return 1
    print(f"selftest ok: GetScadutreeBlessing reproduces {len(DRIFT_SELFTEST_EXPECTED)} known field pairs")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("pairs", nargs="*", help="<va in A>:<va in B>")
    ap.add_argument("--a", default="eldenring-deobf.bin")
    ap.add_argument("--b", default="eldenring-deobf-1.17.2.bin")
    ap.add_argument("--max", type=int, default=400, help="shape: instructions decoded per side")
    ap.add_argument("--show", action="store_true", help="shape: print both listings side by side")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--diff", action="store_true", help="instruction-level diff of the bodies")
    mode.add_argument("--drift", action="store_true", help="report struct field displacement moves")
    ap.add_argument("--bytes", type=lambda s: int(s, 0), default=None,
                    help="--diff: compare a fixed byte window instead of the .pdata extent")
    ap.add_argument("--gap", action="store_true",
                    help="--diff: no .pdata record, so decode the leaf's own extent")
    ap.add_argument("--context", type=int, default=6, help="--diff: identical lines kept around a change")
    ap.add_argument("--full", action="store_true", help="--diff: print every identical instruction")
    ap.add_argument("--pair", nargs=2, metavar=("VA_A:LEN", "VA_B:LEN"),
                    help="--drift: operator-bounded windows instead of the extents")
    ap.add_argument("--base", action="append", default=[], help="--drift: only this base register")
    ap.add_argument("--label", default="pair", help="--drift: heading for the report")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()
    if args.selftest:
        return selftest(args)
    cs = capstone()
    md = cs.Cs(cs.CS_ARCH_X86, cs.CS_MODE_64)
    d = image_dir()
    a_blob = (d / args.a).read_bytes()
    b_blob = (d / args.b).read_bytes()
    if args.drift:
        md.detail = True
        specs = []
        if args.pair:
            specs.append((parse_len_pair(args.pair[0]), parse_len_pair(args.pair[1])))
        for pair in args.pairs:
            a_s, b_s = pair.split(":")
            specs.append(((int(a_s, 16), None), (int(b_s, 16), None)))
        if not specs:
            ap.error("--drift needs --pair VA:LEN VA:LEN or an A:B pair")
        for a_spec, b_spec in specs:
            a, b = drift_bodies(md, a_blob, b_blob, a_spec, b_spec, args)
            drift(cs, md, a, b, tuple(args.base), args.label, a_spec[0], b_spec[0])
        return 0
    bad = 0
    for pair in args.pairs:
        a_s, b_s = pair.split(":")
        a_va, b_va = int(a_s, 16), int(b_s, 16)
        if args.diff:
            diff_pair(md, a_blob, b_blob, a_va, b_va, args)
        elif shape_pair(md, a_blob, b_blob, a_va, b_va, args):
            bad += 1
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
