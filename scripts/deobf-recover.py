#!/usr/bin/env python3
"""Read an Arxan-obfuscated function in the flat ELDEN RING image: linearize, trace or recover it.

Arxan turns most function entries into a `jmp` into its own .text section and disperses the real
instruction stream across scattered basic blocks linked by unconditional jumps, with call/ret
replaced by `lea rsp`/`mov [rsp]`/`jmp [rsp]` stack gadgets. Raw `objdump` of such a function
shows a `jmp` into the blob followed by ~40 bytes of never-executed garbage. Three modes, from
cheapest to most complete:

  --read   Static linearizer (was scripts/deobf-read.py). Follows unconditional dispersion `jmp`s
           transparently, recognizes the ret-gadget (`jmp qword [rsp-8]`) as the `ret`, flags real
           `call` targets and `[arxan]` scaffolding. Conditional branches are shown in place and
           only the fall-through is followed, so multi-branch output is one path plus annotated
           branch targets. `--raw` prints the thunk region's raw disassembly for contrast.
  --trace  One concrete executed path under Unicorn (was scripts/deobf-emulate.py). Static
           following cannot resolve Arxan's opaque dispatch (`jmp qword [rsp-8]` gadgets whose
           target was computed by `movabs reg,<addr>` + stack shuffles); executing it does, and
           each resolved indirect transfer is flagged `==> DISPATCH`. Direct calls into game
           .text are recorded and skipped; unmapped reads get zero pages on demand. Genuinely
           VM-interpreted stubs spin and hit the loop guard -- the signal they need real
           devirtualization. `--arxan` also prints the scaffolding instructions.
  (default) Whole-function CFG recovery by multi-path emulation: every path is explored with
           generational search -- run under Unicorn forcing a schedule of real-branch directions;
           each real conditional branch beyond the schedule spawns a child schedule with that
           branch flipped. Unicorn resolves the gadget dispatch on every path, so the union of
           paths is the real function's control-flow graph over game-.text instructions. Output:
           basic blocks with successors, plus the real call targets. Approximate by
           construction: branch directions are forced (flags ignored), so a path may reach a
           state the real inputs never would; such paths derail and are dropped, but their blocks
           up to the derail are still recovered. Genuine VM stubs saturate the path budget
           without converging. Bounds: --paths (default 400), per-path --budget 1500 insns.

Usage
  scripts/deobf-recover.py 0x140aedd40                    # recover the whole CFG
  scripts/deobf-recover.py --read 0x140aedd40             # linearize statically (budget 120)
  scripts/deobf-recover.py --read --raw 0x140aedd40       # raw disasm of the thunk region
  scripts/deobf-recover.py --trace --budget 400 0x...     # one executed path
  scripts/deobf-recover.py --selftest
  ER_DEOBF=eldenring-deobf.bin scripts/deobf-recover.py --read 0x140110820   # 1.16.2, thunk table on

The image is `$ER_DEOBF` when set, else `--image`, else `scripts/er_game_image.py`'s 2.7.2.0 image
(`eldenring-deobf-1.17.2.bin`). The game and Arxan code ranges come from its section table, and the
entry-thunk annotations of `scripts/arxan-thunks.tsv` (measured on 1.16.2) are used only when the
image read is that build. unicorn + capstone auto-provision via `uv run --with unicorn --with
capstone`. `scripts/bake-function.py` loads this file by path and uses `load_image`, `Recover`,
`coalesce`, `in_game` and `in_arx`; `scripts/bake-corpus.py` uses `find_deobf`.
"""
import argparse, os, struct, sys
from collections import Counter, defaultdict, deque
from pathlib import Path

try:
    import unicorn, capstone  # noqa
except ImportError:
    if os.environ.get("_DR2_BOOT") != "1":
        os.environ["_DR2_BOOT"] = "1"
        os.execvp("uv", ["uv", "run", "--with", "unicorn", "--with", "capstone",
                         "python3", os.path.abspath(__file__)] + sys.argv[1:])
    sys.exit("unicorn/capstone unavailable and uv bootstrap failed")

from unicorn import (Uc, UC_ARCH_X86, UC_MODE_64, UC_PROT_ALL, UcError, UC_HOOK_CODE,
                     UC_HOOK_MEM_READ_UNMAPPED, UC_HOOK_MEM_WRITE_UNMAPPED, UC_HOOK_MEM_FETCH_UNMAPPED)
from unicorn.x86_const import (UC_X86_REG_RSP, UC_X86_REG_RIP, UC_X86_REG_RAX,
                               UC_X86_REG_RCX, UC_X86_REG_RDX, UC_X86_REG_R8, UC_X86_REG_R9)
from capstone import Cs, CS_ARCH_X86, CS_MODE_64

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_game_image  # noqa: E402 - repo-local, and the sys.path line above is what makes it work

BASE = 0x140000000
IMAGE_NAME = er_game_image.IMAGE_NAME
#: PE TimeDateStamp of the 1.16.2 image `arxan-thunks.tsv` was measured on.
THUNKS_BUILD_STAMP = 0x69E21187
#: Game code and Arxan code ranges, taken from the image by `load_image`.
ARX = []
GAME = (0, 0)
STACK, SSIZE = 0x7f0000000000, 0x200000
SCRATCH = 0x600000000000
SENT = 0x1337133713370000
JCC = {"je", "jne", "jz", "jnz", "ja", "jae", "jb", "jbe", "jg", "jge", "jl", "jle",
       "js", "jns", "jo", "jno", "jp", "jnp"}
#: `--image`, set by `main`; `find_deobf` honours it after `$ER_DEOBF`.
IMAGE_ARG = None


def in_arx(v): return any(lo <= v < hi for lo, hi in ARX)
def in_game(v): return GAME[0] <= v < GAME[1]


def find_deobf():
    """`$ER_DEOBF`, else `--image`, else the 2.7.2.0 image `er_game_image` locates."""
    for explicit in (os.environ.get("ER_DEOBF"), IMAGE_ARG):
        if explicit:
            if os.path.exists(explicit):
                return explicit
            for directory in (er_game_image.REPO, *er_game_image.REPO.parents):
                if (directory / os.path.basename(explicit)).is_file():
                    return str(directory / os.path.basename(explicit))
            sys.exit(f"{explicit} not found")
    path = er_game_image.image_path()
    if path is None:
        sys.exit(f"{er_game_image.missing_reason()} (or set ER_DEOBF=/path)")
    return str(path)


def pe_stamp(img):
    return struct.unpack_from("<I", img, struct.unpack_from("<I", img, 0x3C)[0] + 8)[0]


def set_ranges(img):
    """Game code is the first `.text` up to `.interpr`; Arxan's is `.interpr` and the second `.text`."""
    global ARX, GAME
    pe = struct.unpack_from("<I", img, 0x3C)[0]
    count = struct.unpack_from("<H", img, pe + 6)[0]
    opt = struct.unpack_from("<H", img, pe + 20)[0]
    sections = []
    for i in range(count):
        o = pe + 24 + opt + 40 * i
        vsize, va = struct.unpack_from("<II", img, o + 8)
        sections.append((img[o:o + 8].rstrip(b"\0"), BASE + va, BASE + va + vsize))
    texts = [s for s in sections if s[0] == b".text"]
    interp = next(s for s in sections if s[0] == b".interpr")
    GAME = (texts[0][1], interp[1])
    ARX = [(interp[1], interp[2]), (texts[1][1], texts[1][2])]


def load_image():
    """The image's bytes, with `GAME` and `ARX` set from its section table."""
    img = open(find_deobf(), "rb").read()
    set_ranges(img)
    return img


def load_thunks(img):
    """`{thunk_va: (target, kind, resume)}` from arxan-thunks.tsv, only for the 1.16.2 image."""
    here = os.path.dirname(os.path.abspath(__file__))
    p = os.path.join(here, "arxan-thunks.tsv")
    m = {}
    if pe_stamp(img) != THUNKS_BUILD_STAMP:
        return m
    if os.path.exists(p):
        for line in open(p).read().splitlines()[1:]:
            f = line.split("\t")
            if len(f) >= 5:
                m[int(f[0], 16)] = (int(f[2], 16), f[3], int(f[4], 16))
    return m


def new_uc(img):
    """A Unicorn with the image mapped at `BASE`, a stack whose return address is the sentinel,
    and the four argument registers pointing into a scratch page."""
    uc = Uc(UC_ARCH_X86, UC_MODE_64)
    uc.mem_map(BASE, (len(img) + 0xFFF) & ~0xFFF, UC_PROT_ALL)
    uc.mem_write(BASE, img)
    uc.mem_map(STACK, SSIZE); uc.mem_map(SCRATCH, 0x100000); uc.mem_map(SENT & ~0xFFF, 0x1000)
    rsp = STACK + SSIZE // 2
    uc.mem_write(rsp, SENT.to_bytes(8, "little")); uc.reg_write(UC_X86_REG_RSP, rsp)
    for r in (UC_X86_REG_RCX, UC_X86_REG_RDX, UC_X86_REG_R8, UC_X86_REG_R9):
        uc.reg_write(r, SCRATCH + 0x1000)

    def hu(uc, acc, addr, size, val, _):
        try: uc.mem_map(addr & ~0xFFF, 0x1000)
        except UcError: pass
        return True

    uc.hook_add(UC_HOOK_MEM_READ_UNMAPPED | UC_HOOK_MEM_WRITE_UNMAPPED | UC_HOOK_MEM_FETCH_UNMAPPED, hu)
    return uc


# --------------------------------------------------------------------------------------------
# --read: static linearizer
# --------------------------------------------------------------------------------------------


def read_raw(img, va, out=sys.stdout):
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    print(f"; raw disassembly at {hex(va)} (Arxan thunk region -- note dead bytes after the jmp):", file=out)
    for ins in md.disasm(img[va - BASE:va - BASE + 64], va):
        print(f"  {ins.address:x}: {ins.mnemonic} {ins.op_str}", file=out)


def read_linear(img, va, budget, thunks, out=sys.stdout):
    md = Cs(CS_ARCH_X86, CS_MODE_64)

    def one(a):
        for ins in md.disasm(img[a - BASE:a - BASE + 16], a):
            return ins
        return None

    start = va
    if va in thunks:
        tgt, kind, res = thunks[va]
        print(f"; {hex(va)} is an ARXAN THUNK  [{kind}]  entry-> {hex(tgt)}  real code @ {hex(res)}", file=out)
        start = res if kind == "stub-return" else tgt

    print(f"; linearized from {hex(start)} (following Arxan dispersion jumps):", file=out)
    a, seen, n, calls = start, set(), 0, []
    while n < budget:
        if a in seen:
            print(f"  ; <- loops back to {hex(a)}", file=out)
            break
        seen.add(a)
        ins = one(a)
        if ins is None:
            print(f"  {a:x}: <undecodable / dead bytes>", file=out)
            break
        m, o = ins.mnemonic, ins.op_str
        if m == "jmp" and "[" in o and "rsp" in o:
            print(f"  {a:x}: ret            ; Arxan ret-gadget ({m} {o})", file=out)
            break
        if m in ("ret", "retf"):
            print(f"  {a:x}: ret", file=out)
            break
        if m == "jmp" and o.startswith("0x"):
            t = int(o, 16)
            if in_arx(t) or in_game(t):
                a = t          # dispersion link: follow silently
                n += 1
                continue
        tag = "  ; [arxan]" if in_arx(a) else ""
        if m == "call":
            tag = "   <== CALL (real game logic)" + ("" if not in_arx(a) else "  [from arxan blk]")
            if o.startswith("0x"):
                calls.append(int(o, 16))
        print(f"  {a:x}: {m} {o}{tag}", file=out)
        a += ins.size
        n += 1
    if n >= budget:
        print(f"  ; ...budget ({budget}) exhausted at {hex(a)}", file=out)
    if calls:
        print(f"; real call targets: {', '.join(hex(c) for c in dict.fromkeys(calls))}", file=out)


# --------------------------------------------------------------------------------------------
# --trace: one concrete executed path
# --------------------------------------------------------------------------------------------


def trace(img, va, budget, show_arxan, thunks, out=sys.stdout):
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    uc = new_uc(img)
    # Emulate from the true entry so the Arxan stub establishes correct stack state;
    # the resolved continuation is only used for annotation.
    entry = va
    if va in thunks:
        tgt, kind, res = thunks[va]
        print(f"; {hex(va)} ARXAN THUNK [{kind}] entry->{hex(tgt)} real code resumes @ {hex(res)}", file=out)

    rows = []               # (addr, mnem, op, is_arx)
    calls = []
    dispatches = []         # (from_addr, to_addr) resolved indirect transfers
    visited = Counter()
    prev = {"end": None, "addr": None, "was_direct_branch": False}

    def hook_code(uc, address, size, _):
        if address == SENT:
            uc.emu_stop(); return
        # derailment guard: real flow stays in game/arxan .text
        if not (in_game(address) or in_arx(address)):
            rows.append((prev["addr"] or address, "; DERAILED to", hex(address), False))
            uc.emu_stop(); return
        visited[address] += 1
        if visited[address] > 40:         # runaway guard: real loops trace; VM dispatch spins
            rows.append((address, f"; loop/VM guard: {hex(address)} executed >40x", "", in_arx(address)))
            uc.emu_stop(); return
        code = bytes(uc.mem_read(address, size))
        insn = next(md.disasm(code, address), None)
        if insn is None:
            uc.emu_stop(); return
        m, o = insn.mnemonic, insn.op_str
        if m == "int3":               # unreachable after a noreturn call, or padding
            rows.append((address, "int3", "; end (noreturn/padding)", in_arx(address)))
            uc.emu_stop(); return
        # indirect dispatch: control arrived here not by fall-through and not via a direct
        # branch we could read statically
        if prev["end"] is not None and address != prev["end"] and not prev["was_direct_branch"]:
            dispatches.append((prev["addr"], address))
        rows.append((address, m, o, in_arx(address)))
        if m == "call" and o.startswith("0x") and in_game(int(o, 16)):
            calls.append(int(o, 16))
            uc.reg_write(UC_X86_REG_RAX, 0)
            uc.reg_write(UC_X86_REG_RIP, address + size)
            prev.update(end=address + size, addr=address, was_direct_branch=False)
            return
        direct = (m in ("jmp", "je", "jne", "ja", "jb", "jae", "jbe", "jg", "jge",
                        "jl", "jle", "jz", "jnz", "call", "loop") and o.startswith("0x"))
        prev.update(end=address + size, addr=address, was_direct_branch=direct)

    uc.hook_add(UC_HOOK_CODE, hook_code)
    print(f"; emulating from {hex(entry)} (budget {budget} insns)", file=out)
    stopped = None
    try:
        uc.emu_start(entry, SENT, count=budget)
    except UcError as e:
        stopped = f"UcError: {e} at rip={hex(uc.reg_read(UC_X86_REG_RIP))}"

    dset = {f: t for f, t in dispatches}
    for addr, m, o, isx in rows:
        if isx and not show_arxan and m not in ("call",):
            continue  # fold Arxan scaffolding unless --arxan
        line = f"  {addr:x}: {m} {o}"
        if addr in dset:
            line += f"     ==> DISPATCH resolved to {hex(dset[addr])}"
        if m == "call" and o.startswith("0x") and in_game(int(o, 16)):
            line += "   <== real game call"
        print(line, file=out)
    if not show_arxan:
        folded = sum(1 for _, _, _, isx in rows if isx)
        print(f"; ({folded} Arxan scaffolding insns folded; use --arxan to show)", file=out)
    print(f"; executed {len(rows)} insns, {len(dispatches)} resolved dispatches, "
          f"{len(set(calls))} distinct real calls", file=out)
    if calls:
        print(f"; real call targets: {', '.join(hex(c) for c in dict.fromkeys(calls))}", file=out)
    print(f"; end: {'clean return to sentinel' if not stopped else stopped}", file=out)


# --------------------------------------------------------------------------------------------
# default: multi-path recovery
# --------------------------------------------------------------------------------------------


class Recover:
    def __init__(self, img):
        self.img = img
        self.md = Cs(CS_ARCH_X86, CS_MODE_64)
        self.text = {}                 # real addr -> "mnem op"
        self.edges = set()             # (a,b) real control-flow edges
        self.calls = []
        self.terminals = {}            # real addr -> 'ret'|'int3'|'derail'
        self.new_this_gen = 0

    def run(self, entry, schedule, budget):
        uc = new_uc(self.img)
        st = {"prev": None, "jidx": 0, "dirs": [], "visited": Counter(), "n": 0}

        def rec_edge(b):
            if st["prev"] is not None:
                if (st["prev"], b) not in self.edges:
                    self.edges.add((st["prev"], b))
            if b not in self.text:
                self.new_this_gen += 1
            st["prev"] = b

        def hc(uc, address, size, _):
            if address == SENT:
                if st["prev"] is not None: self.terminals[st["prev"]] = "ret"
                uc.emu_stop(); return
            if not (in_game(address) or in_arx(address)):
                if st["prev"] is not None: self.terminals[st["prev"]] = "derail"
                uc.emu_stop(); return
            st["visited"][address] += 1
            if st["visited"][address] > 40:
                uc.emu_stop(); return
            st["n"] += 1
            insn = next(self.md.disasm(bytes(uc.mem_read(address, size)), address), None)
            if insn is None:
                uc.emu_stop(); return
            m, o = insn.mnemonic, insn.op_str
            real = in_game(address)
            if m == "int3":
                if real:
                    self.text[address] = "int3"; rec_edge(address); self.terminals[address] = "int3"
                uc.emu_stop(); return
            if real:
                self.text.setdefault(address, f"{m} {o}")
                rec_edge(address)
            if m == "call" and o.startswith("0x") and in_game(int(o, 16)):
                if real: self.calls.append(int(o, 16))
                uc.reg_write(UC_X86_REG_RAX, 0)
                uc.reg_write(UC_X86_REG_RIP, address + size)
                return
            # force real conditional branches per schedule / generational default
            if real and m in JCC and o.startswith("0x"):
                target = int(o, 16)
                j = st["jidx"]; st["jidx"] += 1
                d = schedule[j] if j < len(schedule) else False
                st["dirs"].append(d)
                uc.reg_write(UC_X86_REG_RIP, target if d else address + size)
                return

        uc.hook_add(UC_HOOK_CODE, hc)
        try:
            # until must not be `SENT`: emu_start stops *before* executing `until`, so
            # until=`SENT` pre-empted the `if address == SENT` code hook and the "ret"
            # terminal was never recorded (returns went unmarked). Stop one page past
            # the sentinel so the hook fires on `RIP == SENT` and records terminals[prev]="ret".
            uc.emu_start(entry, SENT + 0x1000, count=budget)
        except UcError:
            if st["prev"] is not None and st["prev"] not in self.terminals:
                self.terminals[st["prev"]] = "derail"
        return st["dirs"]

    def explore(self, entry, max_paths, budget):
        seen = set()
        wl = deque([()])
        seen.add(())
        paths = 0
        dry = 0
        while wl and paths < max_paths:
            sched = wl.popleft()
            self.new_this_gen = 0
            dirs = self.run(entry, list(sched), budget)
            paths += 1
            dry = dry + 1 if self.new_this_gen == 0 else 0
            if dry > 60:
                break
            # generational: flip each branch beyond the given schedule
            for j in range(len(sched), len(dirs)):
                child = tuple(dirs[:j]) + (not dirs[j],)
                if child not in seen:
                    seen.add(child); wl.append(child)
        return paths


def coalesce(text, edges):
    succ = defaultdict(set); pred = defaultdict(set)
    for a, b in edges:
        succ[a].add(b); pred[b].add(a)
    starts = set()
    addrs = set(text)
    for a in addrs:
        if not pred[a] or len(pred[a]) > 1:
            starts.add(a)
        for p in pred[a]:
            if len(succ[p]) > 1:
                starts.add(a)
    if not starts and addrs:
        starts.add(min(addrs))
    blocks = []
    for s in sorted(starts):
        cur = s; seq = []
        while True:
            seq.append(cur)
            nx = succ[cur]
            if len(nx) == 1:
                n = next(iter(nx))
                if len(pred[n]) == 1 and n not in starts and n in text:
                    cur = n; continue
            break
        blocks.append((s, seq, sorted(succ[seq[-1]])))
    return blocks


def recover(img, entry, max_paths, budget, out=sys.stdout):
    r = Recover(img)
    paths = r.explore(entry, max_paths, budget)
    blocks = coalesce(r.text, r.edges)
    print(f"; RECOVERED FUNCTION @ {hex(entry)}  ({paths} paths explored)", file=out)
    print(f"; {len(r.text)} real instructions, {len(blocks)} basic blocks, "
          f"{len(set(r.calls))} distinct calls\n", file=out)

    def is_gadget(t):
        return (t.startswith("lea rsp, [rsp") or t.startswith("jmp qword ptr [rsp")
                or t.startswith("xchg qword ptr [rsp") or t == "nop")
    folded = 0
    for s, seq, succs in blocks:
        print(f"loc_{s:x}:", file=out)
        for a in seq:
            t = r.text.get(a, "?")
            if is_gadget(t) and a not in r.terminals:
                folded += 1
                continue
            note = ""
            if a in r.terminals: note = f"    ; {r.terminals[a]}"
            if t.startswith("call "):
                note = "    ; real call" + note
            elif t.startswith("movabs") and t.rstrip().endswith(tuple("0123456789abcdef")) and "0x14" in t:
                note = "    ; loads code addr (arxan dispatch target)"
            print(f"    {a:x}: {t}{note}", file=out)
        if succs:
            print(f"      -> {', '.join('loc_%x' % x for x in succs)}", file=out)
        print(file=out)
    if folded:
        print(f"; ({folded} Arxan stack-gadget lines folded)", file=out)
    if r.calls:
        print(f"; call targets: {', '.join(hex(c) for c in dict.fromkeys(r.calls))}", file=out)


def selftest():
    """Synthetic image with a game `.text`, an `.interpr` and an Arxan `.text`: all three modes."""
    import io
    global ARX, GAME
    failures = []

    def check(name, cond):
        if not cond:
            failures.append(name)

    img = bytearray(0x5000)
    pe = 0x80
    struct.pack_into("<I", img, 0x3C, pe)
    img[pe:pe + 4] = b"PE\0\0"
    struct.pack_into("<H", img, pe + 6, 3)
    struct.pack_into("<H", img, pe + 20, 0xF0)
    table = pe + 24 + 0xF0
    for i, (name, va, size) in enumerate(((b".text", 0x1000, 0x1000), (b".interpr", 0x2000, 0x1000),
                                         (b".text", 0x3000, 0x1000))):
        img[table + 40 * i:table + 40 * i + 8] = name.ljust(8, b"\0")
        struct.pack_into("<II", img, table + 40 * i + 8, size, va)
    # Game code at 0x1000: test ecx,ecx; je +7 (to 0x100b); jmp ARX(0x3000) ; 0x100b: ret
    # (0x1006: jmp rel32 to 0x3000 is the dispersion link)
    img[0x1000:0x1004] = b"\x85\xc9\x74\x07"
    img[0x1004] = 0xE9
    struct.pack_into("<i", img, 0x1005, 0x3000 - 0x1009)
    img[0x1009:0x100c] = b"\xcc\xcc\xc3"
    # Arxan block at 0x3000: xor eax,eax; jmp back to game 0x100b (ret).
    img[0x3000:0x3002] = b"\x31\xc0"
    img[0x3002] = 0xE9
    struct.pack_into("<i", img, 0x3003, 0x100B - 0x3007)
    img = bytes(img)
    set_ranges(img)
    check("game range from section table", GAME == (BASE + 0x1000, BASE + 0x2000))
    check("arxan ranges from section table",
          ARX == [(BASE + 0x2000, BASE + 0x3000), (BASE + 0x3000, BASE + 0x4000)])
    check("no thunk table for a non-1.16.2 image", load_thunks(img) == {})

    out = io.StringIO()
    read_linear(img, BASE + 0x1000, 120, {}, out)
    text = out.getvalue()
    check("--read follows the dispersion jmp into arxan", "3000: xor eax, eax  ; [arxan]" in text)
    check("--read ends on the real ret", text.rstrip().endswith("100b: ret"))
    out = io.StringIO()
    trace(img, BASE + 0x1000, 50, False, {}, out)
    text = out.getvalue()
    check("--trace returns to the sentinel", "; end: clean return to sentinel" in text)
    check("--trace folds the arxan instruction", "2 Arxan scaffolding insns folded" in text)
    r = Recover(img)
    r.explore(BASE + 0x1000, 20, 100)
    check("recovery sees both branch directions", {BASE + 0x1004, BASE + 0x100B} <= set(r.text))
    check("recovery marks the ret terminal", r.terminals.get(BASE + 0x100B) == "ret")
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main():
    global IMAGE_ARG
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("va", nargs="?", help="function VA (hex)")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--read", action="store_true", help="static linearizer (no emulation)")
    mode.add_argument("--trace", action="store_true", help="one executed path under Unicorn")
    ap.add_argument("--raw", action="store_true", help="with --read: raw disasm of the thunk region")
    ap.add_argument("--arxan", action="store_true", help="with --trace: print the scaffolding too")
    ap.add_argument("--budget", type=int, default=None,
                    help="instructions: --read 120, --trace 600, recovery 1500 per path")
    ap.add_argument("--paths", type=int, default=400, help="recovery: paths to explore")
    ap.add_argument("--image", default=None, help="flat image (default: the 2.7.2.0 one)")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()
    if args.selftest:
        return selftest()
    if not args.va:
        ap.error("give a function VA")
    IMAGE_ARG = args.image
    va = int(args.va, 16)
    img = load_image()
    if args.read or args.raw:
        if args.raw:
            read_raw(img, va)
        else:
            read_linear(img, va, args.budget or 120, load_thunks(img))
    elif args.trace:
        trace(img, va, args.budget or 600, args.arxan, load_thunks(img))
    else:
        recover(img, va, args.paths, args.budget or 1500)
    return 0


if __name__ == "__main__":
    sys.exit(main())
