# Community Ghidra scripts

Six GhidraScripts for FromSoftware (Dantelion) executables, written by members of the modding
community and donated to this repo. Nothing in the repo builds or runs them. They are kept as the
reference the Python ports were made from, and to be run by hand from Ghidra's Script Manager.

| Script | Author (`@author` header) | What it does |
| --- | --- | --- |
| `DLMethodScraper.java` | vswarte | Recovers function names from the `DLMethodInvoker` usage pattern. |
| `EventFlagMethodNameScraper.java` | Chainfailure | Names event-flag getter callers from the strings they pass. Holds a fixed pointer that has to be updated for each game. |
| `FileCapMakerFinder.java` | Dasaav | Finds the `makeFileCap` functions of `FD4FileCap` derived classes. |
| `FunctionConstParamFinder.java` | vswarte | Lists the constants passed as parameters to the function under the cursor. |
| `StaticDLRtClassFinder.java` | Dasaav | Finds the addresses of static `DLRuntimeClass` objects. |
| `StepperScraper.java` | vswarte | Labels DL2 stepper functions by walking the `_initterm` table for their init functions. |

## License

The files carry only an `@author` line and no license text, and none came with them. Their
license is unknown; ask the authors before redistributing them outside this repo.

## Local changes

The code is as donated. This repo has changed only comments: two `TODO` comments in
`DLMethodScraper.java` and one in `FunctionConstParamFinder.java` were reworded. Each change
shows in `git log -- third_party/ghidra-scripts 'tools/*.java'` (the files lived in `tools/`
before).

## Ports

`scripts/dantelion-static-scraper.py` ports `DLMethodScraper`, `StepperScraper`,
`EventFlagMethodNameScraper` and the constant-argument part of `FunctionConstParamFinder` to run on
a mapped PE image without Ghidra. `FileCapMakerFinder` and `StaticDLRtClassFinder` are not ported:
they depend on Ghidra's symbol table and function manager.

## Running one

Add this directory to Ghidra's script directories (Script Manager, "Manage Script Directories"),
or pass it as `-scriptPath` to a headless run. Do not copy these files into `scripts/ghidra/rt/`:
`scripts/ghidra-query.sh` run with `GHIDRA_SCRIPT_CACHE` set to that directory compiles every
`.java` in it under Ghidra 12.1, and these
have not been checked against it.
