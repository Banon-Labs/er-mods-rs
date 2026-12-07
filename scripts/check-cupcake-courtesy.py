#!/usr/bin/env python3
"""Every script that starts `cupcake` or `opa` caps the cores and threads it takes first.

`cupcake eval` compiles the whole policy bundle to WebAssembly with `opa build`, a Go program
that starts a thread per core, so a suite that runs evaluations in parallel takes the machine.
Measured 2026-10-16: an agent running `test-cupcake-hook-shim.py` and `test-cupcake-policies.py`
directly -- not through `check.sh`, so nothing capped them -- drove the load average to 93 on 16
cores while the user played two games. The user asked that these always be throttled like every
other heavy program here.

So a script under `scripts/` that starts either program must apply the courtesy itself, at
startup, whatever it inherited:

* Python: `cpu_courtesy.apply(...)` (`scripts/cpu_courtesy.py`).
* Shell: source `scripts/lib/cpu-courtesy.sh` and call `cpu_courtesy`, or `cpu_courtesy_hook`
  for a hook on the tool-call path, which must not lower its priority.

Neither Python nor hook courtesy lowers the priority (nice or `SCHED_IDLE`): every one of these
scripts times its calls against fixed caps, and a lowered priority starves them past those caps
while the cores are busy (measured 2026-11-29, see `scripts/cpu_courtesy.py`).

A script starts one when its code -- comments aside -- names the binary as a command: an argv
list beginning `"cupcake"` or `"opa"`, `shutil.which("cupcake")`, a `CUPCAKE_BIN`/`OPA_BIN`
variable, or a shell line running `cupcake eval`, `opa build`, `opa test` and the like.

    python3 scripts/check-cupcake-courtesy.py              # the gate
    python3 scripts/check-cupcake-courtesy.py --selftest   # proves it can still fail
"""

from __future__ import annotations

import argparse
import re
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent

# The courtesy itself, which names the binaries only to describe them; and programs run only from
# scripts/cupcake-hook.sh, which inherit its `cpu_courtesy_hook` and must not lower their priority:
# `cupcake_engine_unlock.py` runs one `opa check` on the hook's engine-failure path, under a 10 s cap.
# `ci-gate-portability.py` names the global `cupcake-hook.sh` only to ask whether the file exists.
EXEMPT = {
    "scripts/cpu_courtesy.py",
    "scripts/lib/cpu-courtesy.sh",
    "scripts/check-cupcake-courtesy.py",
    "scripts/cupcake_engine_unlock.py",
    "scripts/ci-gate-portability.py",
}

PY_STARTS = re.compile(
    r"""\[\s*["'](?:cupcake|opa)["']"""
    r"""|\bshutil\.which\(\s*["'](?:cupcake|opa)["']"""
    r"""|\b(?:CUPCAKE_BIN|OPA_BIN|cupcake_bin|opa_bin)\b"""
    # Running the hook runs cupcake, and a suite that runs it many times at once is the load.
    r"""|cupcake-hook\.sh"""
)
PY_COURTESY = re.compile(r"\bcpu_courtesy\.apply\(")
SH_STARTS = re.compile(
    r"""(?:^|[\s;&|(`])(?:cupcake|opa)\s+(?:eval|build|test|check|fmt|run|inspect)\b"""
    r"""|"\$\{?(?:CUPCAKE_BIN|OPA_BIN)"""
)
SH_COURTESY = re.compile(r"(?:^|[\s;&])cpu_courtesy(?:_hook)?\b(?!\s*\(\))")


def code_lines(text: str, shell: bool) -> list[str]:
    """The lines that are code: no comment lines, and for Python no docstring lines."""
    out = []
    in_doc = None
    for line in text.splitlines():
        stripped = line.strip()
        if not shell:
            if in_doc:
                if in_doc in stripped:
                    in_doc = None
                continue
            for quote in ('"""', "'''"):
                if stripped.startswith(quote) or stripped.startswith(("r" + quote, "f" + quote)):
                    if stripped.count(quote) == 1:
                        in_doc = quote
                    stripped = ""
                    break
            if not stripped:
                continue
        if stripped.startswith("#"):
            continue
        out.append(line)
    return out


def violations(root: Path) -> list[str]:
    found = []
    for path in sorted((root / "scripts").rglob("*")):
        if path.suffix not in (".py", ".sh") or not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        if rel in EXEMPT:
            continue
        shell = path.suffix == ".sh"
        lines = code_lines(path.read_text(encoding="utf-8", errors="replace"), shell)
        starts = SH_STARTS if shell else PY_STARTS
        courtesy = SH_COURTESY if shell else PY_COURTESY
        if any(starts.search(line) for line in lines) and not any(
            courtesy.search(line) for line in lines
        ):
            found.append(rel)
    return found


def check(root: Path) -> int:
    found = violations(root)
    if found:
        print("check-cupcake-courtesy: these scripts start cupcake or opa without yielding the CPU:")
        for rel in found:
            print(f"  {rel}")
        print(
            "Call cpu_courtesy.apply(<name>) at startup (scripts/cpu_courtesy.py), or in a shell "
            "script source scripts/lib/cpu-courtesy.sh and call cpu_courtesy (cpu_courtesy_hook "
            "for a hook on the tool-call path)."
        )
        return 1
    print("check-cupcake-courtesy: OK, every script that starts cupcake or opa yields first")
    return 0


def selftest() -> int:
    failures = []

    def expect(name: str, condition: bool) -> None:
        if not condition:
            failures.append(name)

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "scripts" / "lib").mkdir(parents=True)

        def write(rel: str, text: str) -> None:
            (root / rel).write_text(text, encoding="utf-8")

        write("scripts/quiet.py", "import json\nprint(json.dumps({}))\n")
        expect("a tree with nothing to throttle passes", check(root) == 0)

        cases = {
            "an argv list starting cupcake": 'subprocess.run(["cupcake", "eval", "--harness", "claude"])\n',
            "an argv list starting opa": "subprocess.run(['opa', 'test', '.cupcake'])\n",
            "a which() lookup": 'binary = shutil.which("opa")\n',
            "a binary variable": "subprocess.run([CUPCAKE_BIN, 'eval'])\n",
        }
        for name, body in cases.items():
            write("scripts/suite.py", "import subprocess, shutil\n" + body)
            expect(f"{name} without the courtesy fails", check(root) == 1)
            write(
                "scripts/suite.py",
                "import subprocess, shutil\nimport cpu_courtesy\ncpu_courtesy.apply('suite')\n" + body,
            )
            expect(f"{name} with the courtesy passes", check(root) == 0)

        write("scripts/suite.py", '"""Runs `cupcake eval` and ["cupcake", "eval"] -- in prose."""\n# opa test .cupcake\n')
        expect("the names in a docstring and a comment pass", check(root) == 0)

        write("scripts/hook.sh", '#!/usr/bin/env bash\nprintf x | "$CUPCAKE_BIN" eval --harness claude\n')
        expect("a shell hook without the courtesy fails", check(root) == 1)
        write(
            "scripts/hook.sh",
            '#!/usr/bin/env bash\n. scripts/lib/cpu-courtesy.sh && cpu_courtesy_hook\n'
            'printf x | "$CUPCAKE_BIN" eval --harness claude\n',
        )
        expect("a shell hook with cpu_courtesy_hook passes", check(root) == 0)
        write("scripts/q.sh", "#!/usr/bin/env bash\nopa build -t wasm .\n")
        expect("a shell opa build without the courtesy fails", check(root) == 1)
        write("scripts/q.sh", "#!/usr/bin/env bash\nsource scripts/lib/cpu-courtesy.sh\ncpu_courtesy q\nopa build -t wasm .\n")
        expect("a shell opa build with cpu_courtesy passes", check(root) == 0)
        write("scripts/q.sh", "#!/usr/bin/env bash\ncpu_courtesy() { :; }\nopa build -t wasm .\n")
        expect("defining a function of that name is not applying it", check(root) == 1)

    if failures:
        print("check-cupcake-courtesy --selftest FAILED:")
        for name in failures:
            print(f"  {name}")
        return 1
    print("check-cupcake-courtesy --selftest: OK")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    return selftest() if args.selftest else check(REPO)


if __name__ == "__main__":
    sys.exit(main())
