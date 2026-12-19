# scripts/ghidra/rt -- in-repo Ghidra query toolkit (clean OSGi bundle)

Version-controlled Ghidra `analyzeHeadless` postScripts for querying the persistent ER 1.16.1
runtime-dump project, run from the repo root via `scripts/ghidra-query.sh` with
`GHIDRA_SCRIPT_CACHE` pointed at this directory:

```bash
GHIDRA_SCRIPT_CACHE="$PWD/scripts/ghidra/rt" bash scripts/ghidra-query.sh scripts/ghidra/rt/RtDecomp.java 0x140aec810   # decompile a dump VA
GHIDRA_SCRIPT_CACHE="$PWD/scripts/ghidra/rt" bash scripts/ghidra-query.sh scripts/ghidra/rt/RtSymAddr.java STEP_MoveMap_Update  # resolve symbols
GHIDRA_SCRIPT_CACHE="$PWD/scripts/ghidra/rt" bash scripts/ghidra-query.sh scripts/ghidra/rt/RtSyms.java movemapstep     # keyword symbol search
```

## Why this dir exists (the OSGi-clean contract)

Ghidra 12.1 compiles **every** `.java` in a `-scriptPath` directory as one OSGi bundle. A single
sibling that fails to compile poisons the whole bundle ("class could not be found"), so the passed
script silently fails. The repo's top-level `scripts/ghidra/` holds four Java scripts
(`AnalyzeWithProgress`, `FindFunctionStartsRF`, `FindFunctionStartsRFChunked`, `MCPServeHeadless`)
beside the shell, Python and JSON tooling for project setup, the MCP server and JP term
translation. Nothing checks that those four compile under 12.1, so that directory is not used as a
`-scriptPath`.

**This directory is kept deliberately clean: every `.java` here MUST compile under Ghidra 12.1.**
With `GHIDRA_SCRIPT_CACHE` set to this directory, `scripts/ghidra-query.sh` copies nothing and uses
this directory as `-scriptPath`, so running a script from here compiles only this dir's files.
Without it, the script is copied into `~/ghidra_maporch/gscripts` and that directory is compiled
instead. If you add a helper, verify it compiles by running any script
from here (a compile failure in a sibling will surface as "class could not be found" for the one you
ran). This satisfies the standing rule that everything we run is tracked in the repo -- no out-of-tree
`.java`.

## Notable scripts

- `RtDecomp.java <va>...` -- decompile the function containing each dump VA.
- `RtByName.java <name>...` -- decompile global functions by exact name.
- `RtSymAddr.java <name>...` -- resolve symbol names to addresses (handles namespaced symbols).
- `RtSyms.java <kw>...` -- list symbols whose name contains any keyword.
- `RtStep7.java [op addr [count]]` -- step-table / xref / pointer-table digging (InGameStep steppers).
- `RtCallTargets.java <va>...` -- list every CALL in the function containing each VA, with the
  called function's name.
- `RtDisasm.java <va>...` -- disassemble up to 30 instructions from the entry of the function
  containing each VA, stopping at the first `ret`.
- `RtVtbl.java <mode> <va> [count]` -- raw reads at a VA: `disasm` (instructions from exactly that
  VA), `ptrs` (8-byte words resolved to function/symbol, for vtables), `w4` (4-byte words read as
  RVAs from base 0x140000000 and as-is), `str` (C string), `refs` (references to the VA).
- `RtXrefOff.java <offset>` -- scan every instruction for a scalar operand equal to the offset
  (e.g. a struct field displacement) and list the hits and the unique functions holding them.
- `DumpExecImage.java <out> [base]` -- export the dump's exec image to a flat RVA-aligned file
  (writes `dump-exec.bin`, which is gitignored -- game-derived). Its only consumer was
  `scripts/dump-deobf-shift.py`, DELETED 2026-08-31 as unrepairably cross-version; the remaining
  reader is `scripts/disas-annotate-strings.py --image dump`, which treats that image as
  semantics-only and is not authoritative for any address.
