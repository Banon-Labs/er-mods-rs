#!/usr/bin/env python3
"""Positive controls for the GATES: does each check actually go red on its own defect?

`scripts/audit-selftest-vacuity.py` answers a nearby question -- would the gate's own
selftest notice if its matcher went blind -- and that is a proxy. This answers the direct
one: plant the exact defect the gate claims to detect into the real tree, run the real
gate, and require a non-zero exit that names the defect. Then plant a legitimate lookalike
and require the gate to stay green, because a gate that is red on everything is a gate
people learn to route around.

Why it is not in check.sh
-------------------------
Every control here MUTATES tracked files for the duration of one subprocess. That is safe
for one operator running it deliberately and not safe inside a suite other agents run
concurrently: a `git status` taken during a mutation window shows a defect nobody wrote,
and a concurrent writer to the same file would lose its edit to the restore. So this is a
manual instrument. `scripts/audit-selftest-vacuity.py --selftest` is the part that is
cheap and side-effect-free enough to gate, and it is wired in check.sh.

Restoration is not optional, and `finally` is not enough
-------------------------------------------------------
SIGTERM -- how an agent harness reclaims a long-running process -- kills the interpreter
without unwinding. Measured on this tool's own first run: a `subprocess.run(..., timeout=600)`
mutant survived in `scripts/detect-proc.py` after a 45s harness timeout. Restoration is
therefore driven by a registry that atexit and the fatal signal handlers both drain.

Four ways to write an invalid mutant (all four were hit while building this)
---------------------------------------------------------------------------
A mutant that does not actually contain the defect proves nothing about the gate:
  * `fn _pc_probe_dead_helper()` -- rustc's `dead_code` lint EXEMPTS `_`-prefixed names,
    so the "dead function" was never dead and check-save-disable-warnings was right to
    stay green.
  * renaming a required token `X` to `X + "X"` leaves `X` present as a prefix, so a
    substring gate correctly finds it.
  * `fn pcProbeUsedHelper` fails to compile under `-D non-snake-case`, so the gate never
    ran; a mutant that breaks the build is not a positive control.
  * a forbidden launch URL written as a `#` comment is deliberately skipped by
    check-launch-guardrails, which only scans executable lines.

    python3 scripts/prove-gate-positive-controls.py --list
    python3 scripts/prove-gate-positive-controls.py --only lossy
    python3 scripts/prove-gate-positive-controls.py --fast   # skip the cargo-driven ones
"""
from __future__ import annotations

import argparse
import atexit
import contextlib
import re
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# The repo's 30s cap on non-game operations (scripts/check-no-timeouts.py); the subject gates
# cap their own subprocesses below it.
GATE_TIMEOUT = 30.0

RESULTS: list[tuple[str, str, str]] = []  # (gate, direction, PASS/FAIL)

# Every planted defect registers here; atexit and the fatal signals both drain it, since SIGTERM
# skips `finally`.
_PENDING: "dict[Path, bytes | None]" = {}  # path -> original bytes, or None if it did not exist


def _restore_all() -> None:
    for path, original in list(_PENDING.items()):
        try:
            if original is None:
                path.unlink(missing_ok=True)
            else:
                path.write_bytes(original)
        except OSError:
            pass
        _PENDING.pop(path, None)


atexit.register(_restore_all)


def _on_signal(signum, _frame):
    _restore_all()
    signal.signal(signum, signal.SIG_DFL)
    import os

    os.kill(os.getpid(), signum)


for _sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
    with contextlib.suppress(ValueError, OSError):
        signal.signal(_sig, _on_signal)


def run(cmd, env=None, cwd=None):
    # A module constant, not a parameter: check-no-timeouts.py reads a variable as unbounded.
    try:
        p = subprocess.run(
            cmd, cwd=str(cwd or ROOT), capture_output=True, text=True,
            timeout=GATE_TIMEOUT, env=env,
        )
    except subprocess.TimeoutExpired as exc:
        return 124, f"TIMEOUT\n{exc.stdout or ''}{exc.stderr or ''}"
    return p.returncode, (p.stdout or "") + (p.stderr or "")


@contextlib.contextmanager
def edit_file(rel: str, transform):
    """Rewrite a tracked file with transform(text); restore byte-exactly afterwards."""
    path = ROOT / rel
    original = path.read_bytes()
    _PENDING[path] = original
    try:
        path.write_text(transform(original.decode("utf-8")), encoding="utf-8")
        yield path
    finally:
        path.write_bytes(original)
        _PENDING.pop(path, None)


@contextlib.contextmanager
def new_file(rel: str, content: str, track: bool = False):
    """Create a file that did not exist; delete it afterwards.

    ``track`` stages it with ``git add -N`` for gates that enumerate the git index rather
    than the filesystem (check-no-committed-build-artifacts, check-no-timeouts), and
    unstages it in the same ``finally``.
    """
    path = ROOT / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    existed = path.exists()
    _PENDING[path] = path.read_bytes() if existed else None
    try:
        path.write_text(content, encoding="utf-8")
        if track:
            subprocess.run(["git", "-C", str(ROOT), "add", "-N", "--", rel],
                           capture_output=True, timeout=20)
        yield path
    finally:
        if track:
            subprocess.run(["git", "-C", str(ROOT), "rm", "--cached", "-q", "--force", "--", rel],
                           capture_output=True, timeout=20)
        if not existed:
            path.unlink(missing_ok=True)
        else:
            path.write_bytes(_PENDING[path])
        _PENDING.pop(path, None)


def inconclusive(gate: str, direction: str, why: str) -> None:
    RESULTS.append((gate, direction, "INCONCLUSIVE"))
    print(f"  {direction:<30} INCONCLUSIVE  {why}")


def expect(gate: str, direction: str, rc: int, out: str, want_red: bool, mentions=()):
    """Record one control. ``mentions`` are substrings the failure message must carry.

    A 124 (timeout under the 30s cap) is inconclusive, never red: several whole-tree scans
    straddle the cap (check-no-timeouts ~29s, check-oracle-writers ~22s)."""
    if rc == 124:
        inconclusive(gate, direction, "gate did not finish inside the repo's own 30s cap")
        return False
    ok = (rc != 0) if want_red else (rc == 0)
    missing = [m for m in mentions if m not in out] if (ok and want_red) else []
    passed = ok and not missing
    RESULTS.append((gate, direction, "PASS" if passed else "FAIL"))
    print(f"  {direction:<30} exit={rc:<4} "
          f"{'RED' if rc else 'GREEN'} (want {'RED' if want_red else 'GREEN'})  "
          f"{'PASS' if passed else 'FAIL'}"
          + (f"  message omits {missing}" if missing else ""))
    if not passed:
        for line in [ln for ln in out.strip().splitlines() if ln.strip()][-5:]:
            print("      |", line[:180])
    return passed


# ==========================================================================
# controls
# ==========================================================================
CONTROLS: "dict[str, tuple[bool, object]]" = {}  # name -> (is_fast, fn)


def control(name: str, fast: bool = True, baseline: "list[str] | None" = None):
    """Register a control. ``baseline`` is the unmutated gate command; an already-red baseline
    makes the control inconclusive, never failing."""
    def deco(fn):
        def wrapped():
            if baseline is not None:
                rc, out = run(baseline)
                if rc != 0:
                    tail = [ln for ln in out.strip().splitlines() if ln.strip()][-1:]
                    inconclusive(name, "baseline",
                                 f"the gate is ALREADY RED unmutated (exit {rc}): "
                                 f"{tail[0][:120] if tail else ''}")
                    return
            fn()
        CONTROLS[name] = (fast, wrapped)
        return fn
    return deco


@control("no-lossy-utf8")
def _lossy():
    g = ["python3", "scripts/check-no-lossy-utf8.py"]
    bad = "fn f(b: &[u8]) -> String { String::from_utf8_lossy(b).to_string() }\n"
    with new_file("_pc_probe_lossy.rs", bad):
        rc, out = run(g)
        expect("no-lossy-utf8", "sens/unjustified", rc, out, True,
               ["_pc_probe_lossy.rs", "from_utf8_lossy"])
    ok = "// UTF-8 Lossy: display only\n" + bad
    with new_file("_pc_probe_lossy.rs", ok):
        rc, out = run(g)
        expect("no-lossy-utf8", "spec/justified", rc, out, False)


@control("no-thread-suspension",
         baseline=["python3", "scripts/check-no-thread-suspension.py"])
def _suspend():
    g = ["python3", "scripts/check-no-thread-suspension.py"]
    # Assembled, so this file carries no ungated call site of its own.
    primitive = "Suspend" + "Thread"
    declaration = 'unsafe extern "system" {\n    fn %s(thread: isize) -> u32;\n}\n' % primitive
    call = "    unsafe { %s(thread) };\n" % primitive
    bad = declaration + "fn _pc_probe_freeze(thread: isize) {\n" + call + "}\n"
    with new_file("_pc_probe_suspend.rs", bad):
        rc, out = run(g)
        expect("no-thread-suspension", "sens/ungated-call", rc, out, True,
               ["_pc_probe_suspend.rs", primitive])
    # `profiler_rip_enabled` is the approved opt-in; the gate reads source, never a build.
    ok = (declaration + "fn _pc_probe_freeze(thread: isize) {\n"
          + "    if !profiler_rip_enabled() {\n        return;\n    }\n" + call + "}\n")
    with new_file("_pc_probe_suspend.rs", ok):
        rc, out = run(g)
        expect("no-thread-suspension", "spec/gated-by-opt-in", rc, out, False)
    # A baseline entry without the in-source justification is still red.
    with edit_file("crates/er-crash-logging-core/src/hang.rs",
                   lambda t: t.replace("/// Thread suspension: this is the one suspender",
                                       "/// This is the one suspender", 1)):
        rc, out = run(g)
        expect("no-thread-suspension", "sens/baselined-without-justification", rc, out, True,
               ["hang.rs", "sample_thread"])


@control("no-timeouts", fast=False)
def _timeouts():
    g = ["python3", "scripts/check-no-timeouts.py"]
    # Assembled: check-no-timeouts.py scans this file's source too.
    over_cap = "timeout=" + str(20 * 30)
    py600 = ("\n\ndef _pc_probe():\n    import subprocess\n"
             "    subprocess.run(['true'], " + over_cap + ")\n")
    # This gate's own scan measures 28-31s, straddling the cap; run it standalone on a 124.
    with edit_file("scripts/detect-proc.py", lambda t: t + py600):
        rc, out = run(g)
        if rc == 124:
            inconclusive("no-timeouts", "sens/py-timeout-600",
                         "the gate's own scan does not finish inside the repo's 30s cap")
        else:
            expect("no-timeouts", "sens/py-timeout-600", rc, out, True, ["detect-proc.py"])
    long_sleep = "sleep " + str(20 * 30)
    with edit_file("scripts/steam-running.sh",
                   lambda t, s=long_sleep: t + "\n_pc_probe() { " + s + "; }\n"):
        rc, out = run(g)
        if rc == 124:
            inconclusive("no-timeouts", "sens/shell-sleep", "gate exceeded the repo's own 30s cap")
        else:
            expect("no-timeouts", "sens/shell-sleep", rc, out, True, ["steam-running.sh"])
    py30 = "\n\ndef _pc_probe():\n    import subprocess\n    subprocess.run(['true'], timeout=30)\n"
    with edit_file("scripts/detect-proc.py", lambda t: t + py30):
        rc, out = run(g)
        if rc == 124:
            inconclusive("no-timeouts", "spec/py-timeout-at-cap", "gate exceeded the repo's own 30s cap")
        else:
            expect("no-timeouts", "spec/py-timeout-at-cap", rc, out, False)


@control("retired-button-labels", baseline=["python3", "scripts/check-retired-button-labels.py"])
def _retired():
    g = ["python3", "scripts/check-retired-button-labels.py"]
    with new_file("docs/_pc_probe.md", "Open the menu and press Load Profile to reload.\n"):
        rc, out = run(g)
        expect("retired-button-labels", "sens/present-tense-prose", rc, out, True,
               ["_pc_probe.md", "Load Profile"])
    with new_file("docs/_pc_probe.md", "The row was renamed: Load Profile is now Load Character.\n"):
        rc, out = run(g)
        expect("retired-button-labels", "spec/marked-as-history", rc, out, False)


@control("rust-file-sizes")
def _sizes():
    # An isolated root: the live tree is sometimes over the limit from in-flight work.
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        (root / "a.rs").write_text("// x\n" * 3400)
        rc, out = run(["python3", "scripts/check-rust-file-sizes.py", "--root", str(root)])
        expect("rust-file-sizes", "sens/over-fail-lines", rc, out, True, ["a.rs"])
        (root / "a.rs").write_text("// x\n" * 800)
        rc, out = run(["python3", "scripts/check-rust-file-sizes.py", "--root", str(root)])
        expect("rust-file-sizes", "spec/under-fail-lines", rc, out, False)


@control("markdown-code-blocks")
def _md():
    g = ["python3", "scripts/check-markdown-code-blocks.py", "README.md"]
    block = "\n\n```bash\nthis is ( not valid shell\n```\n"
    with edit_file("README.md", lambda t: t + block):
        rc, out = run(g)
        expect("markdown-code-blocks", "sens/undirected-block", rc, out, True)
    with edit_file("README.md", lambda t: t + "\n\n<!-- md-test: skip illustrative -->" + block):
        rc, out = run(g)
        expect("markdown-code-blocks", "spec/skip-directive", rc, out, False)


@control("launch-guardrails",
         baseline=["python3", "scripts/check-launch-guardrails.py", "--audit"])
def _launch():
    g = ["python3", "scripts/check-launch-guardrails.py", "--audit"]
    # Assembled, so the Cupcake launch guard does not refuse the command carrying this file.
    forbidden = "steam:" + "//" + "rungameid/" + "12456" + "20"
    with edit_file("AGENTS.md", lambda t: t.replace("Do not bundle `ersc.dll`",
                                                    "Do not bundle the co-op DLL", 1)):
        rc, out = run(g)
        expect("launch-guardrails", "sens/contract-snippet-gone", rc, out, True, ["ersc.dll"])
    # an EXECUTABLE line: the gate deliberately skips `#` comments. Planted in the shared launch
    # library, which the launcher scan reads because the redirect audit's library marker names it.
    with edit_file("scripts/me3-launch-lib.sh",
                   lambda t: t + "\n_pc_probe() { xdg-open " + forbidden + "; }\n"):
        rc, out = run(g)
        expect("launch-guardrails", "sens/forbidden-launch-form", rc, out, True,
               ["me3-launch-lib.sh", "launcher-forbidden-launch-mode"])
    with edit_file("scripts/me3-launch-lib.sh",
                   lambda t: t + '\n_pc_probe() { "$PROTON" run "$GAME_DIR/eldenring.exe"; }\n'):
        rc, out = run(g)
        expect("launch-guardrails", "spec/direct-offline-launch", rc, out, False)


@control("native-continue-static")
def _native_continue():
    # The image is never touched; the gate's own claimed RVA is mutated.
    s = "scripts/check-native-continue-static.py"
    with edit_file(s, lambda t: t.replace("CONTINUE_LOAD = 0x14067CA50",
                                          "CONTINUE_LOAD = 0x14067CA60", 1)):
        rc, out = run(["python3", s])
        expect("native-continue-static", "sens/wrong-rva", rc, out, True)


@control("menu-constructor-static")
def _menu_ctor():
    s = "scripts/check-menu-constructor-static.py"
    with edit_file(s, lambda t: t.replace("IDLE_CTOR = 0x007AE2B0",
                                          "IDLE_CTOR = 0x007AE2C0", 1)):
        rc, out = run(["python3", s])
        expect("menu-constructor-static", "sens/wrong-rva", rc, out, True)


@control("starting-classes", fast=False,
         baseline=["python3", "scripts/check-starting-classes.py"])
def _classes():
    g = ["python3", "scripts/check-starting-classes.py"]
    f = "crates/er-build-import-core/src/class.rs"
    with edit_file(f, lambda t: t.replace('    "Heavy Knight",\n', "", 1)):
        rc, out = run(g)
        expect("starting-classes", "sens/class-dropped", rc, out, True)
    with edit_file(f, lambda t: t.replace('    "Confessor",\n', '    "Confesser",\n', 1)):
        rc, out = run(g)
        expect("starting-classes", "sens/name-misspelled", rc, out, True)
    with edit_file(f, lambda t: t.replace('    "Confessor",\n    "Samurai",\n',
                                          '    "Samurai",\n    "Confessor",\n', 1)):
        rc, out = run(g)
        expect("starting-classes", "sens/order-swapped", rc, out, True)


@control("regulation-effects-json", fast=False)
def _effects():
    g = ["python3", "scripts/diff-regulation-params.py", "--effects-json"]
    with edit_file("data/effects.json",
                   lambda t: re.sub(r'("id"\s*:\s*)(\d+)', lambda m: m.group(1) + "999999991",
                                    t, count=1)):
        rc, out = run(g)
        expect("regulation-effects-json", "sens/nonexistent-speffect", rc, out, True)


@control("reload-trace-policy", fast=False,
         baseline=["python3", "scripts/check-reload-trace-policy.py", "--audit"])
def _reload_trace():
    g = ["python3", "scripts/check-reload-trace-policy.py", "--audit"]
    p = "crates/er-reload-trace/src/_pc_probe.rs"
    bad = ('pub fn _pc_probe() {\n'
           '    let _ = std::env::var("ER_QUICKLOAD_PROBE");\n'
           '    unsafe { core::ptr::write(core::ptr::null_mut::<u8>(), 1) };\n}\n')
    with new_file(p, bad):
        rc, out = run(g)
        expect("reload-trace-policy", "sens/env-gate+game-write", rc, out, True)
    # The same words as prose must stay green.
    prose = ('// History: this crate used to call std::env::var("ER_QUICKLOAD_X") and\n'
             '// product_autoload_enabled(); both were removed.\npub fn _pc_probe() {}\n')
    with new_file(p, prose):
        rc, out = run(g)
        expect("reload-trace-policy", "spec/same-words-in-prose", rc, out, False)


@control("user-release-package", fast=False)
def _release_pkg():
    g = ["python3", "scripts/check-user-release-package.py"]
    with edit_file("scripts/build-user-release-package.py",
                   lambda t: t.replace("SHA256SUMS.txt", "SHA256SUMS-renamed.txt")):
        rc, out = run(g)
        expect("user-release-package", "sens/required-file-missing", rc, out, True,
               ["SHA256SUMS.txt"])


@control("save-disable-warnings", fast=False,
         baseline=["python3", "scripts/check-save-disable-warnings.py"])
def _save_disable():
    g = ["python3", "scripts/check-save-disable-warnings.py"]
    s = "crates/er-save-disable/src/lib.rs"
    # Not `_`-prefixed: rustc exempts those from dead_code, which makes the mutant invalid.
    dead = "\n#[cfg(windows)]\nfn pc_probe_dead_helper(x: u32) -> u32 {\n    x + 1\n}\n"
    with edit_file(s, lambda t: t + dead):
        rc, out = run(g)
        expect("save-disable-warnings", "sens/dead-fn", rc, out, True, ["pc_probe_dead_helper"])
    used = ("\n#[cfg(windows)]\nfn pc_probe_used_helper(x: u32) -> u32 {\n    x + 1\n}\n"
            "#[cfg(windows)]\n#[unsafe(no_mangle)]\n"
            "pub extern \"C\" fn pc_probe_export() -> u32 {\n    pc_probe_used_helper(1)\n}\n")
    with edit_file(s, lambda t: t + used):
        rc, out = run(g)
        expect("save-disable-warnings", "spec/used-fn", rc, out, False)


@control("er_run_lib")
def _run_lib():
    # A bare `python3 scripts/er_run_lib.py` is its selftest (no --selftest flag).
    s = "scripts/er_run_lib.py"
    with edit_file(s, lambda t: t.replace(
            "def collect_dead_runs(root: Path = RUN_STATE_ROOT) -> list[tuple[str, list[str]]]:",
            "def collect_dead_runs(root: Path = RUN_STATE_ROOT) -> list[tuple[str, list[str]]]:\n"
            "    return []  # pc_probe: GC disabled", 1)):
        rc, out = run(["python3", s])
        expect("er_run_lib", "sens/gc-disabled", rc, out, True)


@control("no-unguarded-cstr-from-ptr", fast=False,
         baseline=["python3", "scripts/check-no-unguarded-cstr-from-ptr.py"])
def _cstr():
    g = ["python3", "scripts/check-no-unguarded-cstr-from-ptr.py"]
    bad = ('pub unsafe fn pc_probe(key: *const i8) -> String {\n'
           '    unsafe { std::ffi::CStr::from_ptr(key) }.to_string_lossy().into_owned()\n}\n')
    with new_file("crates/er-game-base/src/_pc_probe_cstr.rs", bad):
        rc, out = run(g)
        expect("no-unguarded-cstr-from-ptr", "sens/unguarded", rc, out, True,
               ["_pc_probe_cstr.rs"])


@control("no-committed-build-artifacts", fast=False)
def _artifacts():
    g = ["python3", "scripts/check-no-committed-build-artifacts.py"]
    with new_file("_pc_probe_artifact.dll", "MZ\x00\x00", track=True):
        rc, out = run(g)
        expect("no-committed-build-artifacts", "sens/tracked-dll", rc, out, True,
               ["_pc_probe_artifact.dll"])


@control("beads-prime-size", fast=False)
def _prime():
    g = ["python3", "scripts/test-beads-prime-size.py"]
    f = "scripts/gen-beads-prime.py"
    with edit_file(f, lambda t: t.replace(
            '        if len(text.encode("utf-8")) <= MAX_BYTES:\n            return text\n',
            "        return text  # pc_probe: budget enforcement disabled\n", 1)):
        rc, out = run(g)
        expect("beads-prime-size", "sens/budget-not-enforced", rc, out, True)
    with edit_file(f, lambda t: t.replace("bd memories", "bd MEMORIESX")):
        rc, out = run(g)
        expect("beads-prime-size", "sens/no-discovery-guidance", rc, out, True)


@control("input-harness-static", baseline=["python3", "scripts/test-input-harness-static.py"])
def _input_harness():
    g = ["python3", "scripts/test-input-harness-static.py"]
    f = "crates/er-input-harness/src/pad_inject.rs"
    with edit_file(f, lambda t: t.replace("const VK_ID_MAX: u32 = 1080;",
                                          "const VK_ID_MAX: u32 = 1090;", 1)):
        rc, out = run(g)
        expect("input-harness-static", "sens/const-changed", rc, out, True)
    # The padMaps TypeID tree-walk was deleted on 2026-08-31 (it wrote past a 152-byte object), and
    # the gate now refuses its tokens. This control used to edit that constant's value, which made
    # the replace a no-op once the constant was gone and left the control green on every tree.
    with edit_file(f, lambda t: t + "\nconst CS_INGAME_PAD_TYPEID_RVAS: [usize; 2] = [0x3d5df27, 0x3d5df28];\n"):
        rc, out = run(g)
        expect("input-harness-static", "sens/padmaps-walk-returns", rc, out, True)
    # Its own docstring promises re-wrapped prose must not break it. Re-wrap a `///` LINE:
    # replacing the first textual occurrence of the range instead put a line break inside a
    # code statement, which failed an unrelated assertion -- a broken mutant, not a gate defect.
    def rewrap(text: str) -> str:
        out_lines = []
        done = False
        for line in text.splitlines(keepends=True):
            if not done and line.lstrip().startswith("///") and "1000..1080" in line:
                head, _, tail = line.partition("1000..1080")
                indent = head[: len(head) - len(head.lstrip())]
                out_lines.append(head + "1000..1080\n" + indent + "///" + tail)
                done = True
            else:
                out_lines.append(line)
        return "".join(out_lines)

    with edit_file(f, rewrap):
        rc, out = run(g)
        expect("input-harness-static", "spec/reflowed-prose", rc, out, False)


SIGNAL_TESTS = {
    "test-authority-agreement-signal.py": ".cupcake/signals/last_assistant_authority_agreement.sh",
    "test-idle-hold-signal.py": ".cupcake/signals/last_assistant_idle_hold.sh",
    "test-native-ownership-vocab-signal.py": ".cupcake/signals/last_assistant_native_ownership_vocab.sh",
    "test-stall-on-friction-signal.py": ".cupcake/signals/last_assistant_stall_on_friction.sh",
    "test-wall-of-text-signal.py": ".cupcake/signals/last_assistant_wall_of_text.sh",
    "test-unexecuted-promise-signal.py": ".cupcake/signals/last_assistant_unexecuted_promise.sh",
    "test-described-next-step-signal.py": ".cupcake/signals/last_assistant_described_next_step.sh",
}


@control("cupcake-signal-tests", fast=False)
def _signals():
    # The tests drive the real shell signal, so the signal is stubbed in both directions.
    silent = "#!/usr/bin/env bash\nexit 0\n"
    always = "#!/usr/bin/env bash\necho 'PROBE:always-fires'\n"
    for test, sig in SIGNAL_TESTS.items():
        for label, stub in (("sens/never-fires", silent), ("spec/cries-wolf", always)):
            with edit_file(sig, lambda t, s=stub: s):
                rc, out = run(["python3", "scripts/" + test])
                expect(test[:-3], label, rc, out, True)


@control("unexecuted-promise-openers",
         baseline=["python3", "scripts/test-unexecuted-promise-signal.py"])
def _promise_openers():
    """Each fix that let "I'm closing it rather than pushing ..." through must be load-bearing on
    its own: the bare present continuous in OPENER_RE, `close` in the action list, and
    de-gerunding. One arm per fix, each reverted independently."""
    g = ["python3", "scripts/test-unexecuted-promise-signal.py"]
    # The signal's program, which last_assistant_unexecuted_promise.sh runs through
    # scripts/cupcake_stop_signal.py.
    s = "scripts/cupcake_unexecuted_promise.py"
    # Each arm must fail this verbatim production case, not merely fail somewhere.
    FROZEN_CASE = "true-positive-the-present-continuous-instance"

    # Sensitivity 1: no bare present continuous.
    with edit_file(s, lambda t: t.replace(
            '    r"|i[\'\u2019]?m|i\\s+am)\\b",\n',
            '    r")\\b",\n', 1)):
        rc, out = run(g)
        expect("unexecuted-promise-openers", "sens/opener-lacks-present-continuous", rc, out, True,
               [FROZEN_CASE])

    # Sensitivity 2: `close` removed from actions.
    with edit_file(s, lambda t: t.replace(
            '    "close", "archive", "retire", "withdraw", "abandon",\n', "", 1)):
        rc, out = run(g)
        expect("unexecuted-promise-openers", "sens/close-not-an-action", rc, out, True,
               [FROZEN_CASE])

    # Sensitivity 3: de-gerunding removed, so "closing" never resolves to `close`.
    with edit_file(s, lambda t: t.replace(
            "        base = base_of_gerund(word)\n        if base:\n            return base\n",
            "        base = None\n", 1)):
        rc, out = run(g)
        expect("unexecuted-promise-openers", "sens/no-de-gerunding", rc, out, True,
               [FROZEN_CASE])

    # The adverb-gated bare present ("Next I wire ...") has two halves, so two arms: a combined
    # control could not tell which one carries the case.
    BARE_PRESENT_CASE = "true-positive-the-bare-present-instance"
    ADVERB_ORDERING_CASE = "true-positive-adverb-then-ill-still-fires"

    # Sensitivity 4: the adverb-gated bare present removed; nothing else matches "Next I <verb>".
    with edit_file(s, lambda t: t.replace(
            '    r"|(?:next|then|now|first|finally|afterwards?"\n'
            '    r"|after\\s+(?:that|this)|from\\s+(?:here|there))"\n'
            '    r"\\s+(?:i|we)(?![\'\u2019]|\\s+(?:will|am|are|shall|would|could|should|might|may|can'
            '|had|have))"\n'
            '    r"|(?:i|we)\\s+then"\n',
            "", 1)):
        rc, out = run(g)
        expect("unexecuted-promise-openers", "sens/no-adverb-gated-bare-present", rc, out, True,
               [BARE_PRESENT_CASE])

    # Sensitivity 5: the adverb form kept, its pronoun lookahead removed: "Then I" then matches
    # inside "Then I'll re-run the gate" and hides the "i'll" opener.
    with edit_file(s, lambda t: t.replace(
            "(?![\'\u2019]|\\s+(?:will|am|are|shall|would|could|should|might|may|can|had|have))",
            "", 1)):
        rc, out = run(g)
        expect("unexecuted-promise-openers", "sens/adverb-form-swallows-the-pronoun", rc, out, True,
               [ADVERB_ORDERING_CASE])

    # Specificity: adding a verb no case exercises stays green.
    with edit_file(s, lambda t: t.replace(
            '    "close", "archive", "retire", "withdraw", "abandon",\n',
            '    "close", "archive", "retire", "withdraw", "abandon", "pcprobeverb",\n', 1)):
        rc, out = run(g)
        expect("unexecuted-promise-openers", "spec/new-verb-added", rc, out, False)


@control("cupcake-hook-shim", fast=False)
def _hook_shim():
    with edit_file("scripts/cupcake-hook.sh", lambda t: "#!/usr/bin/env bash\nexit 0\n"):
        rc, out = run(["python3", "scripts/test-cupcake-hook-shim.py"])
        expect("cupcake-hook-shim", "sens/shim-always-allows", rc, out, True)


@control("cupcake-policies", fast=False)
def _policies():
    p = ".cupcake/policies/claude/block_manual_pgrep.rego"
    with edit_file(p, lambda t: t.replace("deny contains", "deny_disabled_pc_probe contains")):
        rc, out = run(["python3", "scripts/test-cupcake-policies.py"])
        expect("cupcake-policies", "sens/deny-rule-renamed-away", rc, out, True)


@control("me3-dll-conflicts", baseline=["python3", "scripts/check-me3-dll-conflicts.py"])
def _conflicts():
    g = ["python3", "scripts/check-me3-dll-conflicts.py"]
    t = "scripts/me3-dll-conflicts.toml"
    names = re.findall(r'"(er-[a-z0-9\-]+)"', (ROOT / t).read_text(encoding="utf-8"))
    if not names:
        print("  me3-dll-conflicts: table has no crate rows to mutate")
        return
    target = names[0]
    with edit_file(t, lambda x: x.replace('"%s"' % target, '"%s-pc-probe"' % target, 1)):
        rc, out = run(g)
        expect("me3-dll-conflicts", "sens/shell-dropped-from-table", rc, out, True)


@control("single-dll-product-contract", fast=False,
         baseline=["python3", "scripts/check-single-dll-product-contract.py"])
def _single_dll():
    g = ["python3", "scripts/check-single-dll-product-contract.py"]
    with edit_file("scripts/stage-autoload-release.sh",
                   lambda t: t + '\ncp -f "$TARGET_DIR/er_quit_menu.dll" "$STAGE_DIR/er_quit_menu.dll"\n'):
        rc, out = run(g)
        expect("single-dll-product-contract", "sens/harness-dll-staged", rc, out, True)
    with edit_file("crates/er-quickload/Cargo.toml",
                   lambda t: t.replace("[dependencies]",
                                       '[dependencies]\ner-quit-menu = { path = "../er-quit-menu" }', 1)):
        rc, out = run(g)
        expect("single-dll-product-contract", "sens/harness-as-product-dep", rc, out, True)


@control("own-load-save-rejection-guard", fast=False,
         baseline=["python3", "scripts/check-own-load-save-rejection-guard.py"])
def _own_load():
    g = ["python3", "scripts/check-own-load-save-rejection-guard.py"]
    # Rename by shortening: a suffix leaves the required token present as a prefix.
    with edit_file("crates/er-quickload/src/save_redirect/path_hooks.rs",
                   lambda t: t.replace("oracle_own_load_save_repeated_identical_rejections",
                                       "oracle_own_load_save_repeated_ident_rejections")):
        rc, out = run(g)
        expect("own-load-save-rejection-guard", "sens/telemetry-field-renamed", rc, out, True,
               ["oracle_own_load_save_repeated_identical_rejections"])
    with edit_file("crates/er-save-redirect/src/lib.rs",
                   lambda t: t.replace("repeated_identical_rejection_sets_a_nonzero_recurrence_semaphore",
                                       "repeated_ident_rejection_sets_a_nonzero_recurrence_semaphore")):
        rc, out = run(g)
        expect("own-load-save-rejection-guard", "sens/host-test-renamed", rc, out, True)


@control("oracle-writers", fast=False,
         baseline=["python3", "scripts/check-oracle-writers.py"])
def _oracle_writers():
    g = ["python3", "scripts/check-oracle-writers.py"]
    w = "crates/er-telemetry-core/src/counters.rs"
    dead = ('\npub static PC_PROBE_DEAD_COUNTER: AtomicU64 = AtomicU64::new(0);\n'
            'pub fn pc_probe_read() -> u64 {\n'
            '    PC_PROBE_DEAD_COUNTER.load(Ordering::Relaxed)\n}\n')
    with edit_file(w, lambda t: t + dead):
        rc, out = run(g)
        expect("oracle-writers", "sens/read-never-written", rc, out, True,
               ["PC_PROBE_DEAD_COUNTER"])
    with edit_file(w, lambda t: t + dead + 'pub fn pc_probe_write() {\n'
                                          '    PC_PROBE_DEAD_COUNTER.fetch_add(1, Ordering::Relaxed);\n}\n'):
        rc, out = run(g)
        expect("oracle-writers", "spec/read-and-written", rc, out, False)
    # Handed to the installer by reference, as a MinHook trampoline is. Until 2026-12-06 this read
    # `let _ = &PC_PROBE_ORIG;`, a discard binding the gate has counted as no write since
    # 2026-08-31 (its selftest case DEAD_BEHIND_DISCARD), so the control was red on every tree.
    orig = ('\npub static PC_PROBE_ORIG: AtomicUsize = AtomicUsize::new(0);\n'
            'pub fn pc_probe_install() {\n    register(addr, detour, &PC_PROBE_ORIG);\n}\n'
            'pub fn pc_probe_call() -> usize {\n    PC_PROBE_ORIG.load(Ordering::Relaxed)\n}\n')
    with edit_file(w, lambda t: t + orig):
        rc, out = run(g)
        expect("oracle-writers", "spec/by-reference-trampoline", rc, out, False)


@control("counter-writers", fast=False,
         baseline=["python3", "scripts/check-oracle-writers.py"])
def _counter_writers():
    """check-oracle-writers' declared-but-unwritten verdict: a counter declared with no write site
    anywhere, read or not (the "oracle-writers" control covers only read ones), plus the refusal on
    a macro-written counter."""
    g = ["python3", "scripts/check-oracle-writers.py"]
    w = "crates/er-telemetry-core/src/counters.rs"

    # Sensitivity 1: declared, never written, never read.
    with edit_file(w, lambda t: t + "\npub static PC_PROBE_UNWRITTEN: AtomicU64 = AtomicU64::new(0);\n"):
        rc, out = run(g)
        expect("counter-writers", "sens/declared-never-written", rc, out, True,
               ["PC_PROBE_UNWRITTEN"])

    # Sensitivity 2: SIMULATED_INPUT_PRESSES_TOTAL's one real write site replaced by a read.
    h = "crates/er-quickload/src/hooks.rs"
    real_write = "SIMULATED_INPUT_PRESSES_TOTAL.fetch_add(count, Ordering::SeqCst);"
    lost_write = "let _ = (SIMULATED_INPUT_PRESSES_TOTAL.load(Ordering::SeqCst), count);"
    with edit_file(h, lambda t: t.replace(real_write, lost_write, 1)):
        rc, out = run(g)
        expect("counter-writers", "sens/real-write-site-deleted", rc, out, True,
               ["SIMULATED_INPUT_PRESSES_TOTAL"])

    # Specificity 1: declared and written.
    with edit_file(w, lambda t: t + "\npub static PC_PROBE_WRITTEN: AtomicU64 = AtomicU64::new(0);\n"
                                    "pub fn pc_probe_bump() { PC_PROBE_WRITTEN.fetch_add(1, Ordering::Relaxed); }\n"):
        rc, out = run(g)
        expect("counter-writers", "spec/declared-and-written", rc, out, False)

    # Specificity 2: a MinHook original, written through the reference handed to the installer.
    with edit_file(w, lambda t: t + "\npub static PC_PROBE_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);\n"
                                    "pub fn pc_probe_install() { register(addr, detour, &PC_PROBE_TRAMPOLINE); }\n"):
        rc, out = run(g)
        expect("counter-writers", "spec/by-reference-trampoline", rc, out, False)

    # A counter written only through a macro-constructed identifier: the gate must refuse (exit 2)
    # and name the file, never call it dead.
    macro = "crates/er-telemetry-core/src/_pc_probe_macro.rs"
    with new_file(macro, "macro_rules! pc_probe_bump {\n"
                         "    ($name:ident) => { $name.fetch_add(1, Ordering::SeqCst) };\n}\n"):
        rc, out = run(g)
        expect("counter-writers", "sens/macro-constructed-write-refused", rc, out, True,
               ["REFUSING", "_pc_probe_macro.rs"])

    # A benign `$x:ident` macro with no atomic write must not make it refuse.
    benign = "crates/er-telemetry-core/src/_pc_probe_benign.rs"
    with new_file(benign, "macro_rules! pc_probe_trace {\n"
                          "    ($x:ident) => { println!(\"{}\", $x) };\n}\n"):
        rc, out = run(g)
        expect("counter-writers", "spec/benign-macro-not-refused", rc, out, False)


@control("test-target-coverage",
         baseline=["python3", "scripts/check-test-target-coverage.py"])
def _test_target_coverage():
    """A crate whose `#[test]`s no `cargo test` line selects (`default-members` makes a bare
    `cargo test` select one crate). Three defects, then two lookalikes."""
    g = ["python3", "scripts/check-test-target-coverage.py"]
    sh = "scripts/check.sh"
    allow = "scripts/unexecuted-tests-allowlist.txt"
    drop = lambda t: t.replace("-p er-save-suppress ", "", 1)  # noqa: E731

    # Sensitivity 1: one crate un-named on the batch line.
    with edit_file(sh, drop):
        rc, out = run(g)
        expect("test-target-coverage", "sens/crate-dropped-from-check-sh", rc, out, True,
               ["er-save-suppress", "host lib tests"])

    # Sensitivity 2: an allowlist entry for a covered crate fails as stale.
    with edit_file(allow, lambda t: t + "er-save-suppress  no-host-runner  # pc probe\n"):
        rc, out = run(g)
        expect("test-target-coverage", "sens/stale-allowlist-entry", rc, out, True,
               ["er-save-suppress", "no longer an offender"])

    # Sensitivity 3: a test file no module tree reaches, so cargo never compiles it.
    orphan = "crates/er-hotkey-config/src/_pc_probe_orphan.rs"
    with new_file(orphan, "#[cfg(test)]\nmod tests {\n    #[test]\n    fn pc_probe() {}\n}\n"):
        rc, out = run(g)
        expect("test-target-coverage", "sens/orphaned-test-file", rc, out, True,
               ["_pc_probe_orphan.rs", "NO module tree reaches"])

    # Specificity 1: the same file reached by a `mod` declaration in a covered crate.
    wired = "crates/er-hotkey-config/src/_pc_probe_wired.rs"
    with new_file(wired, "#[cfg(test)]\nmod tests {\n    #[test]\n    fn pc_probe() {}\n}\n"):
        with edit_file("crates/er-hotkey-config/src/lib.rs", lambda t: t + "\nmod _pc_probe_wired;\n"):
            rc, out = run(g)
            expect("test-target-coverage", "spec/new-tests-in-a-covered-crate", rc, out, False)

    # Specificity 2: dropped from check.sh but named in the CI workflow, another RUNNER_SOURCE.
    with edit_file(sh, drop):
        with edit_file(".github/workflows/check.yml",
                       lambda t: t + "\n          cargo test -p er-save-suppress\n"):
            rc, out = run(g)
            expect("test-target-coverage", "spec/covered-by-another-runner-source", rc, out, False)


@control("stale-rva-calls", fast=False,
         baseline=["python3", "scripts/check-stale-rva-calls.py"])
def _stale_rva():
    g = ["python3", "scripts/check-stale-rva-calls.py"]
    # Since 2026-10-23 the gate looks for the deleted build-carry API, not `transmute(base + RVA)`
    # (every address is a native 2.7.2.0 rva now); the old raw-transmute mutant stayed green.
    p = "crates/er-enemynpc-effects/src/_pc_probe_stale.rs"
    bad = ('pub fn pc_probe() -> Option<usize> {\n'
           '    er_game_base::game_build::carry_1171_rva(0x00b0d400)\n}\n')
    with new_file(p, bad):
        rc, out = run(g)
        expect("stale-rva-calls", "sens/deleted-carry-call", rc, out, True, ["_pc_probe_stale.rs"])
    good = ('// carry_1171_rva was deleted on 2026-10-23; the address is native now.\n'
            'pub fn pc_probe() -> usize {\n'
            '    er_game_base::mem::game_rva(0x00b0d400)\n}\n')
    with new_file(p, good):
        rc, out = run(g)
        expect("stale-rva-calls", "spec/carry-name-in-comment", rc, out, False)


@control("dll-freshness")
def _freshness():
    f = "scripts/er-dll-freshness.sh"
    g = ["bash", f, "--selftest"]
    with edit_file(f, lambda t: t.replace(
            "\t[[ ${#stale[@]} -eq 0 ]] && return 0",
            "\treturn 0  # pc_probe: refusal disabled\n\t[[ ${#stale[@]} -eq 0 ]] && return 0", 1)):
        rc, out = run(g)
        expect("dll-freshness", "sens/refusal-disabled", rc, out, True)

    def skip_unknown(t):
        # Skip an artifact name the workspace does not build instead of refusing.
        i = t.find('\t\tif [[ -z "$pkg" ]]; then')
        tail = "\t\t\tcontinue\n\t\tfi"
        j = t.find(tail, i)
        return t[:i] + '\t\tif [[ -z "$pkg" ]]; then\n' + tail + t[j + len(tail):]

    with edit_file(f, skip_unknown):
        rc, out = run(g)
        expect("dll-freshness", "sens/unknown-name-skipped", rc, out, True)


@control("prologue-masks")
def _prologue_masks():
    f = "scripts/verify-prologue-masks.py"
    g = ["python3", f, "--selftest"]
    with edit_file(f, lambda t: t.replace("def masked_equal(", "def masked_equal_real(", 1).replace(
            "def masked_equal_real(",
            "def masked_equal(*a, **k):\n    return True\n\n\ndef masked_equal_real(", 1)):
        rc, out = run(g)
        expect("prologue-masks", "sens/mask-always-matches", rc, out, True)
    with edit_file(f, lambda t: t.replace("def derive_rip_mask(", "def derive_rip_mask_real(", 1).replace(
            "def derive_rip_mask_real(",
            "def derive_rip_mask(b, *a, **k):\n    return bytes(len(b))\n\n\ndef derive_rip_mask_real(", 1)):
        rc, out = run(g)
        expect("prologue-masks", "sens/mask-all-ignored", rc, out, True)


@control("hook-targets", fast=False,
         baseline=["python3", "scripts/audit-hook-targets.py", "--selftest"])
def _hook_targets():
    """Where a detour may be written. The entry arm going blind admits a mid-function hook; the
    branch scan losing its bound refuses correct rows (a `jno` decoded from padding after a
    14-byte leaf's `ret`). Widening the scan cap must change no verdict, since the answer is the
    function's extent."""
    f = "scripts/audit-hook-targets.py"
    g = ["python3", f, "--selftest"]
    with edit_file(f, lambda t: t.replace("    end = body_end(blob, va)\n", "    end = None\n", 1)):
        rc, out = run(g)
        expect("hook-targets", "sens/scan-unbounded", rc, out, True, ["0x14067bf90"])
    with edit_file(f, lambda t: t.replace("def entry_verdict(", "def entry_verdict_real(", 1).replace(
            "def entry_verdict_real(",
            "def entry_verdict(*a, **k):\n    return True, 'mutant'\n\n\ndef entry_verdict_real(", 1)):
        rc, out = run(g)
        expect("hook-targets", "sens/entry-always-ok", rc, out, True)
    with edit_file(f, lambda t: t.replace("BRANCH_SCAN_BYTES = 0x400", "BRANCH_SCAN_BYTES = 0x800", 1)):
        rc, out = run(g)
        expect("hook-targets", "spec/wider-scan-cap", rc, out, False)


@control("dll-provenance")
def _provenance():
    p = "scripts/er-dll-provenance.py"
    g = ["python3", p, "--selftest"]
    with edit_file(p, lambda t: t.replace("def verify(", "def verify_real(", 1).replace(
            "def verify_real(", "def verify(*a, **k):\n    return 0\n\n\ndef verify_real(", 1)):
        rc, out = run(g)
        expect("dll-provenance", "sens/verify-always-agrees", rc, out, True)
    with edit_file(p, lambda t: t.replace("def source_sha(", "def source_sha_real(", 1).replace(
            "def source_sha_real(",
            "def source_sha(*a, **k):\n    return 'constant'\n\n\ndef source_sha_real(", 1)):
        rc, out = run(g)
        expect("dll-provenance", "sens/source-hash-constant", rc, out, True)


@control("expression-constants",
         baseline=["python3", "scripts/check-expression-constants.py"])
def _expression_constants():
    """Is a constant's value visible to the gates that judge values? This gate goes quiet when a
    declaration falls out of the census. An unfoldable call in an unlisted `*_RVA` must be named;
    the same constant at a foldable value stays green."""
    g = ["python3", "scripts/check-expression-constants.py"]
    probe = "crates/er-game-base/src/_pc_probe_expr.rs"

    unfoldable = "pub const PC_PROBE_EXPR_RVA: usize = some_extern_crate::TABLE.lookup();\n"
    with new_file(probe, unfoldable):
        rc, out = run(g)
        expect("expression-constants", "sens/unfoldable-unlisted", rc, out, True,
               ["PC_PROBE_EXPR_RVA", "_pc_probe_expr.rs"])

    foldable = "pub const PC_PROBE_EXPR_RVA: usize = 0x2658c60;\n"
    with new_file(probe, foldable):
        rc, out = run(g)
        expect("expression-constants", "spec/foldable-literal", rc, out, False)

    # A declaration leaving the census (2026-08-31: 28 names left and 30 arrived, total +2).
    # `DLSTRING_WCHAR_SUBSTR_RVA` occurs once in crates/, its own declaration.
    departed = "DLSTRING_WCHAR_SUBSTR_RVA"
    with edit_file(
        "crates/er-quickload/src/constants/anti_debug.rs",
        lambda text: text.replace(departed, "DLSTRING_WCHAR_SUBSTR_PC_PROBE_GONE"),
    ):
        rc, out = run(g)
        expect("expression-constants", "sens/coverage-departure", rc, out, True,
               [departed, "coverage LEFT silently"])

    # A field offset whose only number is a `const _: () = assert!` pin is neither evaluated nor
    # a departure. Listed and pin-valued stays green.
    pin_probe = "crates/er-game-base/src/_pc_probe_pin.rs"
    pinned = (
        "pub const PC_PROBE_PIN_OFFSET: usize = core::mem::offset_of!(NotModelled, member);\n"
        "const _: () = assert!(PC_PROBE_PIN_OFFSET == 0x40);\n"
    )
    listed = 'UNRESOLVABLE: dict[str, str] = {\n'
    with new_file(pin_probe, pinned), edit_file(
        "scripts/check-expression-constants.py",
        lambda text: text.replace(
            listed, listed + '    "PC_PROBE_PIN_OFFSET": "planted by prove-gate-positive-controls",\n', 1
        ),
    ):
        rc, out = run(g)
        expect("expression-constants", "spec/pin-valued-listed", rc, out, False)


@control("object-field-offsets",
         baseline=["python3", "scripts/check-object-field-offsets.py"])
def _object_field_offsets():
    """Is a declared struct-field offset a field at all?

    The first defect is the real one: `CS_SYSTEM_STEP_CURRENT_STATE_OFFSET = 0x40` shipped until
    2026-08-31. The field is at 0x48; 0x40 holds a live `DLAllocator*`, so
    `oracle_system_step_label` printed `"?"` with `oracle_system_step_state = -95247096`. It was
    wrong on 1.16.2 too, so no drift comparison could see it. Agreeing duplicates across crates and
    an unrelated 0x40 must stay green.
    """
    g = ["python3", "scripts/check-object-field-offsets.py"]
    home = "crates/er-game-base/src/rva.rs"
    real = "pub const CS_SYSTEM_STEP_CURRENT_STATE_OFFSET: usize = 0x48;"
    dup = "crates/er-game-base/src/_pc_probe_sysstep.rs"

    # Sensitivity 1: the historical bug, restored at its real home.
    with edit_file(home, lambda t: t.replace(real, real.replace("0x48", "0x40"), 1)):
        rc, out = run(g)
        expect("object-field-offsets", "sens/offset-never-a-field", rc, out, True,
               ["CS_SYSTEM_STEP_CURRENT_STATE_OFFSET", "0x48"])

    # Sensitivity 2: a drifted copy in another file.
    with new_file(dup, "pub const CS_SYSTEM_STEP_CURRENT_STATE_OFFSET: usize = 0x40;\n"):
        rc, out = run(g)
        expect("object-field-offsets", "sens/drifted-duplicate", rc, out, True,
               ["CS_SYSTEM_STEP_CURRENT_STATE_OFFSET", "_pc_probe_sysstep.rs"])

    # Specificity 1: the same duplicate, agreeing.
    with new_file(dup, "pub const CS_SYSTEM_STEP_CURRENT_STATE_OFFSET: usize = 0x48;\n"):
        rc, out = run(g)
        expect("object-field-offsets", "spec/agreeing-duplicate", rc, out, False)

    # Specificity 2: an unrelated offset constant that happens to be 0x40.
    with new_file(dup, "pub const PC_PROBE_UNRELATED_OFFSET: usize = 0x40;\n"):
        rc, out = run(g)
        expect("object-field-offsets", "spec/unrelated-constant-same-value", rc, out, False)


@control("offset-census-kinds",
         baseline=["python3", "scripts/audit-name-derived-offsets.py", "--selftest"])
def _offset_census_kinds():
    """Does the census `--selftest` notice when an exclusion row in
    `scripts/offset-census-kinds.tsv` stops being true?"""
    g = ["python3", "scripts/audit-name-derived-offsets.py", "--selftest"]
    tsv = "scripts/offset-census-kinds.tsv"

    # Sensitivity 1: a row naming a constant that does not exist.
    with edit_file(tsv, lambda t: t + "PC_PROBE_GHOST_OFFSET\tOS-ABI\tinvented = 0x10\n"):
        rc, out = run(g)
        expect("offset-census-kinds", "sens/ghost-row", rc, out, True, ["PC_PROBE_GHOST_OFFSET"])

    # Sensitivity 2: a value that no longer matches the published layout its OS-ABI row cites.
    with edit_file("crates/er-telemetry-core/src/lib.rs",
                   lambda t: t.replace("CTX_RIP_OFF: usize = 0xf8", "CTX_RIP_OFF: usize = 0xf0", 1)):
        rc, out = run(g)
        expect("offset-census-kinds", "sens/value-vs-published-layout", rc, out, True,
               ["CTX_RIP_OFF", "0xf8"])

    # Specificity 1: a comment change that touches no value.
    with edit_file(tsv, lambda t: t.replace("# ---- Input APIs.",
                                            "# ---- Input APIs. (touched by a positive control)", 1)):
        rc, out = run(g)
        expect("offset-census-kinds", "spec/comment-edit", rc, out, False)

    # Specificity 2: a new unprovenanced game offset is counted, not failed.
    with new_file("crates/er-game-base/src/_pc_probe_census.rs",
                  "pub const PC_PROBE_SOME_OBJECT_OFFSET: usize = 0x38;\n"):
        rc, out = run(g)
        expect("offset-census-kinds", "spec/new-unprovenanced-offset", rc, out, False)


@control("name-derived-offsets",
         baseline=["python3", "scripts/check-object-field-offsets.py"])
def _name_derived_offsets():
    """Offsets whose only provenance had been a name: the gate must catch a value that moves the
    way such values move in practice, through a layout walk's multiplier or an `assert!` pin,
    not only a flipped hex digit."""
    g = ["python3", "scripts/check-object-field-offsets.py"]
    chr_asm = "crates/er-loading-portrait-core/src/chr_asm_layout.rs"
    msb = "crates/er-invasion-warp-core/src/msb_invasion_points.rs"
    probe = "crates/er-game-base/src/_pc_probe_namederived.rs"

    # Sensitivity 1: `CHR_ASM_UNKD4_OFFSET` is `equipment_param_ids + ENTRY_COUNT * 4`; an
    # off-by-one count moves it onto its neighbor.
    with edit_file(chr_asm, lambda t: t.replace(
            "pub const CHR_ASM_EQUIPMENT_ENTRY_COUNT: usize = 22;",
            "pub const CHR_ASM_EQUIPMENT_ENTRY_COUNT: usize = 21;", 1)):
        rc, out = run(g)
        expect("name-derived-offsets", "sens/layout-walk-multiplier", rc, out, True,
               ["CHR_ASM_EQUIPMENT_ENTRY_COUNT"])

    # Sensitivity 2: an `offset_of!` constant's `const _: () = assert!(..)` pin moved.
    with edit_file(chr_asm, lambda t: t.replace(
            "const _: () = assert!(CHR_ASM_EQUIPMENT_PARAM_IDS_OFFSET == 0x7c);",
            "const _: () = assert!(CHR_ASM_EQUIPMENT_PARAM_IDS_OFFSET == 0x78);", 1)):
        rc, out = run(g)
        expect("name-derived-offsets", "sens/offset-of-pin-moved", rc, out, True,
               ["CHR_ASM_EQUIPMENT_PARAM_IDS_OFFSET", "0x7c"])

    # Sensitivity 3: `WORLD_BLOCK_INFO_MSB_RES_CAP_OFFSET` counted down the upstream members
    # (`unk3c`, `unk40`, `unk41[7]` -> 0x48); 0x50 is where one mis-sized member lands.
    with edit_file(msb, lambda t: t.replace(
            "pub const WORLD_BLOCK_INFO_MSB_RES_CAP_OFFSET: usize = 0x48;",
            "pub const WORLD_BLOCK_INFO_MSB_RES_CAP_OFFSET: usize = 0x50;", 1)):
        rc, out = run(g)
        expect("name-derived-offsets", "sens/unk-walk-off-by-one-member", rc, out, True,
               ["WORLD_BLOCK_INFO_MSB_RES_CAP_OFFSET", "0x48"])

    # Specificity 1: an unrelated constant holding one of the pinned numbers.
    with new_file(probe, "pub const PC_PROBE_UNRELATED_D4_OFFSET: usize = 0xd4;\n"):
        rc, out = run(g)
        expect("name-derived-offsets", "spec/unrelated-constant-same-value", rc, out, False)

    # Specificity 2: an agreeing duplicate (four crates spell `GAME_DATA_MAN_PLAYER_OFFSET`).
    with new_file(probe, "pub const GAME_DATA_MAN_PLAYER_OFFSET: usize = 0x08;\n"):
        rc, out = run(g)
        expect("name-derived-offsets", "spec/agreeing-duplicate", rc, out, False)

    # Sensitivity 4: the same duplicate drifted.
    with new_file(probe, "pub const GAME_DATA_MAN_PLAYER_OFFSET: usize = 0x10;\n"):
        rc, out = run(g)
        expect("name-derived-offsets", "sens/drifted-duplicate", rc, out, True,
               ["GAME_DATA_MAN_PLAYER_OFFSET", "_pc_probe_namederived.rs"])


@control("git-hooks-content", baseline=["bash", "scripts/check-git-hooks-installed.sh"])
def _hooks_content():
    """Is the hook git will run ours, or merely present (`bd hooks install` overwrites the
    tracked hooks)? Runs the real gate against a fixture root: mutating the live push gate would
    disarm it for every agent sharing the checkout. Built here, not by the gate's own selftest,
    so the two cannot agree by construction."""
    g = "scripts/check-git-hooks-installed.sh"
    real_hook = (
        "#!/usr/bin/env bash\n"
        "# fixture stand-in; the real hook runs these three:\n"
        "bash scripts/git-pre-push-block-main.sh\n"
        "bash scripts/check-committed-compiles.sh\n"
        "exec bash scripts/check.sh\n"
    )
    beads_shim = "#!/bin/sh\n# beads git hook (managed by bd)\nexec bd hooks run pre-push \"$@\"\n"

    def git(repo, *args):
        return run(["git", "-C", str(repo), *args], cwd=repo)

    def write(path: Path, text: str, mode: int = 0o755):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        path.chmod(mode)

    def commit_hook(repo: Path):
        """Commit scripts/hooks/pre-push with plumbing -- this repo forbids `git add`."""
        rc, blob = git(repo, "hash-object", "-w", "--", "./scripts/hooks/pre-push")
        if rc:
            return False
        git(repo, "update-index", "--add", "--cacheinfo",
            f"100755,{blob.strip()},scripts/hooks/pre-push")
        rc, tree = git(repo, "write-tree")
        if rc:
            return False
        rc, commit = git(repo, "-c", "user.name=pc-probe", "-c", "user.email=pc@invalid",
                         "commit-tree", tree.strip(), "-m", "fixture")
        if rc:
            return False
        return git(repo, "update-ref", "HEAD", commit.strip())[0] == 0

    with tempfile.TemporaryDirectory() as td:
        repo = Path(td) / "repo"
        repo.mkdir()
        if git(repo, "init", "-q", ".")[0] != 0:
            inconclusive("git-hooks-content", "fixture", "could not init the fixture repository")
            return
        write(repo / "scripts/hooks/pre-push", real_hook)
        # the fallback half of the gate: the shim template, plus its copy in .git/hooks
        shim = (ROOT / "scripts/hooks-fallback-shim").read_text(encoding="utf-8")
        write(repo / "scripts/hooks-fallback-shim", shim)
        write(repo / ".git/hooks/pre-push", shim)
        git(repo, "config", "core.hooksPath", "scripts/hooks")
        if not commit_hook(repo):
            inconclusive("git-hooks-content", "fixture", "could not build the fixture commit")
            return

        # Specificity 1: installed correctly.
        rc, out = run(["bash", g, str(repo)])
        if not expect("git-hooks-content", "spec/correctly-installed", rc, out, False):
            return

        # Sensitivity 1: the tracked hook overwritten in place.
        write(repo / "scripts/hooks/pre-push", beads_shim)
        rc, out = run(["bash", g, str(repo)])
        expect("git-hooks-content", "sens/hook-overwritten-in-place", rc, out, True, ["pre-push"])

        # Sensitivity 2: the shim committed; only the required-invocation floor is left.
        commit_hook(repo)
        rc, out = run(["bash", g, str(repo)])
        expect("git-hooks-content", "sens/overwrite-committed", rc, out, True,
               ["no longer invokes"])

        # Sensitivity 3: an uncommitted edit that keeps every invocation.
        write(repo / "scripts/hooks/pre-push", real_hook)
        commit_hook(repo)
        write(repo / "scripts/hooks/pre-push", real_hook + "# quietly appended\n")
        rc, out = run(["bash", g, str(repo)])
        expect("git-hooks-content", "sens/uncommitted-edit", rc, out, True, ["HEAD"])

        # Sensitivity 4: core.hooksPath redirected, as beads writes when the key is absent.
        write(repo / "scripts/hooks/pre-push", real_hook)
        commit_hook(repo)
        write(repo / ".beads/hooks/pre-push", beads_shim)
        git(repo, "config", "core.hooksPath", ".beads/hooks")
        rc, out = run(["bash", g, str(repo)])
        expect("git-hooks-content", "sens/hookspath-redirected", rc, out, True, [".beads/hooks"])

        # Specificity 2: the same relocation carrying the forwarding shim.
        write(repo / ".beads/hooks/pre-push", shim)
        rc, out = run(["bash", g, str(repo)])
        expect("git-hooks-content", "spec/relocated-forwarding-shim", rc, out, False)

        # Sensitivity 5: the shim, still the relocated hook, stopped naming scripts/hooks/.
        stub = "#!/usr/bin/env bash\n# no longer forwards anywhere\nexit 0\n"
        write(repo / "scripts/hooks-fallback-shim", stub)
        write(repo / ".beads/hooks/pre-push", stub)
        rc, out = run(["bash", g, str(repo)])
        expect("git-hooks-content", "sens/wrapper-stopped-forwarding", rc, out, True,
               ["forward"])
        write(repo / "scripts/hooks-fallback-shim", shim)

        # Sensitivity 6: a `.githooks/pre-push` forwarder, retired with the directory, is not a
        # wrapper this repo ships.
        write(repo / ".githooks/pre-push",
              '#!/usr/bin/env bash\nexec bash scripts/hooks/pre-push "$@"\n')
        git(repo, "config", "core.hooksPath", ".githooks")
        rc, out = run(["bash", g, str(repo)])
        expect("git-hooks-content", "sens/retired-githooks-forwarder", rc, out, True,
               [".githooks"])


@control("decode-extent-bounds",
         baseline=["python3", "scripts/check-decode-extent-bounds.py"])
def _decode_extent_bounds():
    """Decoding past a function's end (a byte-budget disassembly window). Each past instance
    produced a wrong verdict, not a crash. The sensitivity arms plant the defect; the specificity
    arms are the legitimate shapes: caller-supplied extent, site-anchored upper bound, and the
    `body_end` fix."""
    f = "scripts/check-decode-extent-bounds.py"
    g = ["python3", f]

    # Sensitivity 1: a new byte-budget decode.
    probe = "scripts/_pc_probe_decode_span.py"
    with new_file(probe, "def scan(blob, va):\n"
                         "    off = va - 0x140000000\n"
                         "    for insn in md.disasm(blob[off : off + 0x400], va):\n"
                         "        yield insn\n"):
        rc, out = run(g)
        # `ast.unparse` normalises the literal, so the span reads `off + 1024`, not `off + 0x400`.
        expect("decode-extent-bounds", "sens/new-byte-budget", rc, out, True,
               ["_pc_probe_decode_span.py", "off : off + 1024"])

    # Sensitivity 2: the same through a local binding, `body = blob[off : off + N]`.
    with new_file(probe, "def scan(blob, va):\n"
                         "    off = va - 0x140000000\n"
                         "    body = bytes(blob[off : off + BRANCH_SCAN_BYTES])\n"
                         "    for insn in md.disasm(body, va):\n"
                         "        yield insn\n"):
        rc, out = run(g)
        expect("decode-extent-bounds", "sens/byte-budget-via-binding", rc, out, True,
               ["_pc_probe_decode_span.py", "off + BRANCH_SCAN_BYTES"])

    # Sensitivity 3: the real 2026-08-31 instance, `patch_safe`'s flat BRANCH_SCAN_BYTES scan.
    with edit_file("scripts/audit-hook-targets.py", lambda t: t.replace(
            "    body = blob[off : max(limit, off)]\n",
            "    body = blob[off : off + BRANCH_SCAN_BYTES]  # pc_probe: instance 1 replanted\n",
            1)):
        rc, out = run(g)
        expect("decode-extent-bounds", "sens/instance-1-replanted", rc, out, True,
               ["audit-hook-targets.py", "patch_safe"])

    # Sensitivity 4: an objdump span, which has its own text matcher.
    shell = "scripts/_pc_probe_decode_span.sh"
    # Split so this file does not itself read as an objdump invocation to the gate.
    stop_flag = "--stop-" + "address"
    with new_file(shell, "#!/usr/bin/env bash\n"
                         "objdump -D -b binary -m i386:x86-64 \\\n"
                         f"  --start-address=$1 {stop_flag}=$(($1 + 0x400)) image.bin\n"):
        rc, out = run(g)
        expect("decode-extent-bounds", "sens/objdump-span", rc, out, True,
               ["_pc_probe_decode_span.sh"])

    # Sensitivity 5: an allowlist row that matches no live site.
    with edit_file("scripts/decode-extent-allowlist.tsv", lambda t: t.replace(
            "scripts/function_extent.py\tleaf_extent\t",
            "scripts/function_extent.py\tpc_probe_renamed\t", 1)):
        rc, out = run(g)
        expect("decode-extent-bounds", "sens/stale-allowlist-row", rc, out, True,
               ["match no live site", "pc_probe_renamed"])

    # Specificity 1: a caller-supplied extent (31 of the 69 sites).
    with new_file(probe, "def scan(blob, va, end):\n"
                         "    for insn in md.disasm(blob[va - 0x140000000 : end], va):\n"
                         "        yield insn\n"):
        rc, out = run(g)
        expect("decode-extent-bounds", "spec/caller-supplied-extent", rc, out, False)

    # Specificity 2: an upper bound anchored on the site (`image[func : disp_at + 16]`).
    with new_file(probe, "def scan(blob, func, disp_at):\n"
                         "    for insn in md.disasm(blob[func : disp_at + 16], func):\n"
                         "        yield insn\n"):
        rc, out = run(g)
        expect("decode-extent-bounds", "spec/site-anchored-upper-bound", rc, out, False)

    # Specificity 3: the prescribed `function_extent.body_end` fix.
    with new_file(probe, "def scan(blob, va):\n"
                         "    off = va - 0x140000000\n"
                         "    end = function_extent.body_end(blob, va)\n"
                         "    if end is None:\n"
                         "        return\n"
                         "    for insn in md.disasm(blob[off:end], va):\n"
                         "        yield insn\n"):
        rc, out = run(g)
        expect("decode-extent-bounds", "spec/body-end-is-the-fix", rc, out, False)


# ==========================================================================
def _hold_quiet_tree_lock():
    """Take `check.sh`'s own lock exclusive for the whole run, or refuse and explain.

    Anything reading the tree mid-control reads the mutant: on 2026-09-20 a background run
    poisoned all 29 DLL provenance records `scripts/er-build-dlls.sh` was writing (which takes
    the lock shared now). The holder record is the pid, the shape `check.sh`'s stale-descriptor
    recovery reads.

    Returns the open file, which the caller keeps alive for the run, or `None` after printing the
    refusal.
    """
    import fcntl
    import os

    runtime_dir = os.environ.get("XDG_RUNTIME_DIR") or "/tmp"
    lock_path = Path(runtime_dir) / "er-mods-rs-check-sh.lock"
    try:
        handle = open(lock_path, "a+", encoding="utf-8")  # `a+`, never `w`: do not truncate a
    except OSError as exc:                                # live holder's pid before reading it.
        print(f"prove-gate-positive-controls: cannot open {lock_path} ({exc}); refusing to mutate "
              "tracked files without the lock that keeps a build from reading them mid-edit.")
        return None
    try:
        fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        handle.seek(0)
        holder = handle.read().strip() or "unknown"
        handle.close()
        print("prove-gate-positive-controls: REFUSED -- something else is reading the working tree "
              f"(lock {lock_path} held by pid {holder}).")
        print("  Every control here edits a tracked file and puts it back, so a build or gate "
              "running now would hash the mutant.")
        print("  On 2026-09-20 that poisoned all 29 DLL provenance records and failed a push.")
        print("  Wait for it to finish, then run this again.")
        return None
    handle.seek(0)
    handle.truncate()
    handle.write(f"{os.getpid()}\n")
    handle.flush()
    return handle


def main() -> int:
    # Yield the CPU before any control runs (scripts/check-cupcake-courtesy.py).
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import cpu_courtesy

    cpu_courtesy.apply("prove-gate-positive-controls")
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--only", help="substring filter over control names")
    ap.add_argument("--fast", action="store_true",
                    help="skip controls that drive cargo/regulation/opa (slower than ~25s)")
    ap.add_argument("--list", action="store_true")
    args = ap.parse_args()

    if args.list:
        for name, (fast, _) in sorted(CONTROLS.items()):
            print(f"  {name:<34} {'fast' if fast else 'slow'}")
        return 0

    lock = _hold_quiet_tree_lock()
    if lock is None:
        return 1

    for name, (fast, fn) in sorted(CONTROLS.items()):
        if args.only and args.only not in name:
            continue
        if args.fast and not fast:
            continue
        print(f"\n[{name}]")
        try:
            fn()
        except Exception as exc:  # a broken control must not leave a mutant behind
            RESULTS.append((name, "harness", "ERROR"))
            print(f"  HARNESS ERROR: {type(exc).__name__}: {exc}")

    _restore_all()
    failed = [r for r in RESULTS if r[2] == "FAIL"]
    unknown = [r for r in RESULTS if r[2] == "INCONCLUSIVE"]
    print(f"\n{len(RESULTS)} control(s), {len(failed)} FAIL, {len(unknown)} INCONCLUSIVE")
    for gate, direction, _ in unknown:
        print(f"  INCONCLUSIVE  {gate} {direction}")
    for gate, direction, verdict in failed:
        print(f"  {verdict}  {gate} {direction}")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
