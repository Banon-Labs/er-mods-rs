#!/usr/bin/env bash
# Tear down a live Elden Ring run the moment an edited file contributes to a DLL that run loaded.
# Once such a file changes, the run's loaded code no longer matches the source, so anything
# observed in it is evidence about a build that no longer exists. Runs from the PostToolUse hook
# on Edit/MultiEdit/Write.
#
# The test, in order:
#
#   1. outside the repo, or gitignored inside it   -> skip (build output and logs never make a run
#      stale; that is what stops a log line killing a run)
#   2. nothing live                                -> skip (nothing at stake, and no cargo run)
#   3. the loaded-DLL set cannot be determined     -> FALLBACK: tear down (see fail safe below)
#   3a. every workspace DLL loaded was built by    -> skip; a DLL from another tree drops out of
#       another checkout                              the loaded set either way (`build_tree_of`:
#                                                     this tree's target dir, a provenance
#                                                     record's `repo_root`, or `<tree>/target/`;
#                                                     unknown origin counts as this tree)
#   4. under an inert top-level directory, or a    -> skip, unless a crate's build reads it
#      prose file (.md/.txt/...) outside every        (`include_str!`/`include_bytes!` anywhere,
#      crate                                          or a literal path in a build script): then
#                                                     it counts as that crate's source, as in 5
#   5. inside a workspace crate                    -> tear down IFF that package is in the
#      dependency closure of the loaded cdylibs, else skip
#   6. anything else                               -> FALLBACK: tear down
#
# The loaded-DLL set comes from the live `me3` command line's `-p <profile>`, whose `[[natives]]`
# entries name the DLLs, mapped back to packages by cdylib target name from `cargo metadata` (four
# crates override `[lib] name`, so the package name would miss them). The closure walks every
# path-dependency edge, dev and build included: that only over-triggers, the safe direction.
#
# Cost (15 runs each, 2026-08-04): gitignored/outside-repo short-circuit ~25 ms; full classify
# ~57 ms idle, ~125 ms with the game eating CPU (`cargo metadata --no-deps` is 22 ms). Classify
# runs only while a run is live. The crate map is not cached: a map stale by one Cargo.toml edit
# would fail open.
#
# Anything that cannot be answered (profile, crate map, path) tears down. Every check appends one
# tab-separated line to $ER_SENTINEL_LOG (default
# ${XDG_STATE_HOME:-$HOME/.local/state}/er-mods-rs/stale-run-sentinel.log): timestamp, verdict,
# branch, edited path, reason, live profiles, killed pids.
#
# Usage
#   scripts/er-stale-run-sentinel.sh check <path>              # tear down if <path> feeds a loaded DLL
#   scripts/er-stale-run-sentinel.sh verdict <path> [prof...]  # what `check` would decide, kill nothing
#   scripts/er-stale-run-sentinel.sh classify <path> [prof...] # print the verdict, kill nothing
#   scripts/er-stale-run-sentinel.sh teardown                  # unconditional teardown + verify
#   scripts/er-stale-run-sentinel.sh status
#   scripts/er-stale-run-sentinel.sh --selftest
#
# `--selftest` covers the classifier and never calls teardown (a real game may be live). /proc
# discovery and the kill are proven against a decoy by scripts/test-er-stale-run-sentinel-e2e.sh,
# which is destructive and run by hand.
set -uo pipefail

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"

# Outside the repo so the sentinel's own log is never a repo edit and survives `git clean`.
SENTINEL_LOG="${ER_SENTINEL_LOG:-${XDG_STATE_HOME:-$HOME/.local/state}/er-mods-rs/stale-run-sentinel.log}"

# Matched exactly against /proc/<pid>/comm, never as a substring of the command line. The kernel
# caps comm at TASK_COMM_LEN-1 = 15 characters (`start_protected_game.exe` is 24), so each name is
# also compared against its 15-character truncation.
GAME_COMMS=("eldenring.exe" "me3" "start_protected_game.exe")

# `me3` outlives the game it launched; a resident `me3` with no game under it is not a live run.
GAME_ONLY_COMMS=("eldenring.exe" "start_protected_game.exe")

list_live() {
  python3 - "${#GAME_ONLY_COMMS[@]}" "${GAME_ONLY_COMMS[@]}" "${GAME_COMMS[@]}" <<'PY'
import os, sys, glob

COMM_MAX = 15  # TASK_COMM_LEN - 1


def spellings(raw):
    return {raw, raw[:COMM_MAX]}


split = int(sys.argv[1]) + 2
game_only = {s for raw in sys.argv[2:split] for s in spellings(raw)}
names = {s for raw in sys.argv[split:] for s in spellings(raw)}

found = []
for d in glob.glob('/proc/[0-9]*'):
    try:
        comm = open(os.path.join(d, 'comm')).read().strip()
    except OSError:
        continue
    if comm in names:
        found.append((os.path.basename(d), comm))

# A run is live only while a game process is; a lone `me3` husk has loaded no DLL (measured
# 2026-09-17: `me3` still resident after `er-teardown.py --status` read `outcome=clean-exit`).
# This misses the seconds between `me3` starting and the game appearing, when nothing edits source.
if not any(comm in game_only for _, comm in found):
    found = []

for pid, comm in found:
    print(pid, comm)
PY
}

prefix_lines() {
  local line
  while IFS= read -r line; do
    printf '[er-sentinel]   %s\n' "$line"
  done
}

# Never fatal: a hook dying on an unwritable log directory is worse than a missing line.
log_event() {
  local verdict="$1" branch="$2" path="$3" detail="$4" profiles="$5" killed="$6"
  local dir
  dir="$(dirname -- "$SENTINEL_LOG")"
  mkdir -p -- "$dir" 2>/dev/null || return 0
  printf '%s\t%s\t%s\t%s\t%s\tprofiles=%s\tkilled=%s\n' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$verdict" "$branch" "$path" "$detail" \
    "${profiles:--}" "${killed:--}" >>"$SENTINEL_LOG" 2>/dev/null || true
}

# `TERM`, then `KILL`, then verify nothing is left.
teardown() {
  local pids
  pids="$(list_live | awk '{print $1}')"
  if [[ -z "$pids" ]]; then
    return 0
  fi
  # shellcheck disable=SC2086
  kill -TERM $pids 2>/dev/null || true
  for _ in 1 2 3 4 5 6; do
    [[ -z "$(list_live)" ]] && break
    read -r -t 1 </dev/null 2>/dev/null || true
  done
  pids="$(list_live | awk '{print $1}')"
  if [[ -n "$pids" ]]; then
    # shellcheck disable=SC2086
    kill -KILL $pids 2>/dev/null || true
    for _ in 1 2 3 4 5 6; do
      [[ -z "$(list_live)" ]] && break
      read -r -t 1 </dev/null 2>/dev/null || true
    done
  fi
  [[ -z "$(list_live)" ]]
}

# Inside the repo and not gitignored, tracked yet or not: a new untracked `.rs` stales a loaded DLL
# as much as an edit does, so `ls-files` alone is not enough.
is_repo_source() {
  local path="$1"
  [[ -n "$path" ]] || return 1
  local abs
  abs="$(cd -- "$(dirname -- "$path")" 2>/dev/null && pwd)/$(basename -- "$path")" || return 1
  case "$abs" in
    "$REPO_ROOT"/*) ;;
    *) return 1 ;;
  esac
  if git -C "$REPO_ROOT" ls-files --error-unmatch -- "$abs" >/dev/null 2>&1; then
    return 0
  fi
  if git -C "$REPO_ROOT" check-ignore -q -- "$abs" 2>/dev/null; then
    return 1
  fi
  return 0
}

# Does <path> feed a DLL the live run loaded? Prints one tab-separated line:
#
#   Verdict \t branch \t detail \t profiles
#
# Verdict is `TEARDOWN` or `SKIP`; any failure to answer is `TEARDOWN` with a `fallback-*` branch.
# With no profile arguments the live profiles are discovered from /proc; explicit profiles make it
# testable without a game.
classify_path() {
  local path="$1"
  shift
  local mode="discover"
  if [[ $# -gt 0 ]]; then
    mode="explicit"
  fi
  # The path `-` selects `closure` mode: print the live run's crate closure instead of a verdict.
  if [[ "$path" == "-" ]]; then
    mode="closure"
  fi
  python3 - "$REPO_ROOT" "$path" "$mode" "$@" <<'PY'
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib

REPO_ROOT = os.path.realpath(sys.argv[1])
TARGET = sys.argv[2]
MODE = sys.argv[3]
EXPLICIT_PROFILES = sys.argv[4:]

# A hung cargo would hang the agent's hook; under the 30s non-game cap (scripts/check-no-timeouts.py).
CARGO_TIMEOUT_SECONDS = 20.0
COMM_MAX = 15  # TASK_COMM_LEN - 1
ME3_COMM = "me3"
GAME_COMMS = ("eldenring.exe", "start_protected_game.exe")

# Top-level directories nothing compiles from. A directory that comes to hold a workspace crate
# stops counting (`fallback-inert-dir-holds-crates`).
INERT_TOP_LEVEL = {
    "scripts",        # host-side helpers: frida scripts, launch gates, probe drivers, checks
    "docs",           # prose and recon notes
    "tests",          # repo-level agent-guard tests (TypeScript); builds no DLL
    ".beads",         # issue tracker data
    ".cupcake",       # agent policy (Rego) and its tests
    ".github",        # workflow files
    ".githooks",      # git hooks
    ".claude",        # Claude Code settings, skills, and agent worktrees
    ".agents",        # agent configuration
    ".pi",            # Pi harness configuration
}


# Prose outside every crate is inert unless `build_readers` finds a build that reads it. Inside a
# crate the owner decides, since a crate may `include_str!` its own README.
DOC_EXTENSIONS = {".md", ".markdown", ".txt", ".rst"}

SCAN_SKIP_DIRS = {"target", ".git", "node_modules", ".worktrees"}

INCLUDE_RE = re.compile(r'include(?:_str|_bytes)?!\s*\(\s*"([^"\\\n]+)"')
LITERAL_RE = re.compile(r'"([^"\\\n]+)"')


def emit(verdict, branch, detail, profiles):
    print("\t".join([verdict, branch, detail, ",".join(profiles)]))
    raise SystemExit(0)


def is_doc_file(target):
    return os.path.splitext(target)[1].lower() in DOC_EXTENSIONS


def package_dirs_from_fs():
    """Package directories by walking for `Cargo.toml`: the stand-in when cargo metadata fails."""
    out = {}
    for top in ("crates", "tools"):
        for root, dirs, files in os.walk(os.path.join(REPO_ROOT, top)):
            dirs[:] = [d for d in dirs if d not in SCAN_SKIP_DIRS]
            if "Cargo.toml" in files:
                out[os.path.basename(root)] = os.path.realpath(root)
    return out


def fs_cdylib_names(pkg_dir):
    """Cdylib target names from each `Cargo.toml`, or None if any manifest is unreadable (a missing
    name would let its DLL pass as foreign)."""
    names = set()
    for name, d in pkg_dir.items():
        try:
            with open(os.path.join(d, "Cargo.toml"), "rb") as fh:
                manifest = tomllib.load(fh)
        except (OSError, tomllib.TOMLDecodeError):
            return None
        lib = manifest.get("lib") or {}
        if "cdylib" in (lib.get("crate-type") or []):
            pkg = (manifest.get("package") or {}).get("name") or name
            names.add(str(lib.get("name") or pkg).replace("-", "_"))
    return names


def rs_files_under(directory):
    for root, dirs, files in os.walk(directory):
        dirs[:] = [d for d in dirs if d not in SCAN_SKIP_DIRS]
        for name in files:
            if name.endswith(".rs"):
                yield os.path.join(root, name)


def read_text(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            return fh.read()
    except OSError:
        return ""


def build_readers(pkg_dir, build_scripts):
    """Every repo path a crate's build reads, mapped to the crates that read it.

    Derived on every call, since a hand list would go stale in the fail-open direction.

      * `include_str!` / `include_bytes!` / `include!` literals in any `.rs`, resolved against the
        holding file, as rustc does.
      * Every string literal in a build script, resolved against the crate directory (its working
        directory). A literal naming another `.rs` (`#[path = "../../build-support/..."]`) is
        followed, so what that file reads is attributed to every crate that pulls it in.

    A literal that names nothing on disk is ignored. A directory literal covers every file under
    it, unless it is the repo root or holds a crate.
    """
    files = {}
    dirs = {}
    pkg_roots = set(pkg_dir.values())

    def record(path, name):
        real = os.path.realpath(path)
        if not real.startswith(REPO_ROOT + os.sep):
            return
        if os.path.isfile(real):
            files.setdefault(real, set()).add(name)
        elif os.path.isdir(real):
            if any(r == real or r.startswith(real + os.sep) for r in pkg_roots):
                return
            dirs.setdefault(real, set()).add(name)

    for name, d in pkg_dir.items():
        for src in rs_files_under(d):
            for lit in INCLUDE_RE.findall(read_text(src)):
                record(os.path.join(os.path.dirname(src), lit), name)

    for name, scripts in build_scripts.items():
        base = pkg_dir.get(name)
        if base is None:
            continue
        pending = list(scripts)
        seen = set()
        while pending:
            script = os.path.realpath(pending.pop())
            if script in seen or not os.path.isfile(script):
                continue
            seen.add(script)
            text = read_text(script)
            for lit in INCLUDE_RE.findall(text):
                record(os.path.join(os.path.dirname(script), lit), name)
            for lit in LITERAL_RE.findall(text):
                cand = os.path.realpath(os.path.join(base, lit))
                record(cand, name)
                if cand.endswith(".rs") and os.path.isfile(cand):
                    pending.append(cand)
    return files, dirs


def readers_of(target, files, dirs):
    found = set(files.get(target, ()))
    for d, names in dirs.items():
        if target.startswith(d + os.sep):
            found |= names
    return found


def inert_top_level_of(target):
    """The `INERT_TOP_LEVEL` directory this path is under, or None. Pure string work, so it can
    be asked before the crate map exists."""
    rel = os.path.relpath(target, REPO_ROOT)
    if rel.startswith(".."):
        return None
    top = rel.split(os.sep, 1)[0]
    return top if top in INERT_TOP_LEVEL else None


def proc_comm(pid):
    try:
        with open(f"/proc/{pid}/comm") as fh:
            return fh.read().strip()
    except OSError:
        return None


def proc_ppid(pid):
    try:
        with open(f"/proc/{pid}/stat") as fh:
            raw = fh.read()
    except OSError:
        return None
    # comm may contain spaces and parens: split after the last ')'.
    try:
        tail = raw[raw.rindex(")") + 2:].split()
        return int(tail[1])
    except (ValueError, IndexError):
        return None


def proc_argv(pid):
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as fh:
            return [a.decode("utf-8", "replace") for a in fh.read().split(b"\0") if a]
    except OSError:
        return []


def me3_profile_dir(argv):
    for i, a in enumerate(argv):
        if a == "--profile-dir" and i + 1 < len(argv):
            return argv[i + 1]
        if a.startswith("--profile-dir="):
            return a.split("=", 1)[1]
    base = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    return os.path.join(base, "me3", "profiles")


def resolve_profile(value, argv):
    """`-p` takes EITHER a path to a ModProfile OR a bare profile name in the me3 profile dir."""
    if os.path.isfile(value):
        return os.path.realpath(value)
    if os.sep in value:
        return None
    prof_dir = me3_profile_dir(argv)
    for ext in (".me3", ".toml", ".json"):
        cand = os.path.join(prof_dir, value + ext)
        if os.path.isfile(cand):
            return os.path.realpath(cand)
    return None


def discover_profiles():
    """Live me3 profiles, or (None, why) when the loaded set cannot be trusted."""
    me3_pids = set()
    game_pids = set()
    game_names = set()
    for name in GAME_COMMS:
        game_names.add(name)
        game_names.add(name[:COMM_MAX])
    for d in glob.glob("/proc/[0-9]*"):
        pid = int(os.path.basename(d))
        comm = proc_comm(pid)
        if comm is None:
            continue
        if comm == ME3_COMM:
            me3_pids.add(pid)
        elif comm in game_names:
            game_pids.add(pid)

    if not me3_pids and not game_pids:
        return [], None
    if game_pids and not me3_pids:
        return None, "game-live-without-me3"

    # A game process with no live me3 ancestor loaded natives from a profile not read here.
    for pid in game_pids:
        cur = pid
        hops = 0
        while cur and cur != 1 and hops < 32:
            if cur in me3_pids:
                break
            cur = proc_ppid(cur)
            hops += 1
        else:
            return None, f"game-pid-{pid}-has-no-live-me3-ancestor"
        if cur not in me3_pids:
            return None, f"game-pid-{pid}-has-no-live-me3-ancestor"

    profiles = []
    for pid in sorted(me3_pids):
        argv = proc_argv(pid)
        raw = None
        for i, a in enumerate(argv):
            if a in ("-p", "--profile") and i + 1 < len(argv):
                raw = argv[i + 1]
            elif a.startswith("--profile="):
                raw = a.split("=", 1)[1]
        if raw is None:
            return None, f"me3-pid-{pid}-has-no-profile-argument"
        resolved = resolve_profile(raw, argv)
        if resolved is None:
            return None, f"me3-pid-{pid}-profile-unresolvable"
        if resolved not in profiles:
            profiles.append(resolved)
    return profiles, None


def loaded_dll_stems(profiles):
    """Every native the profiles load: lowercased basename (without `.dll`) -> the raw paths."""
    stems = {}
    for prof in profiles:
        try:
            with open(prof, "rb") as fh:
                data = tomllib.load(fh)
        except (OSError, tomllib.TOMLDecodeError):
            return None, f"profile-unparseable:{os.path.basename(prof)}"
        natives = data.get("natives")
        if natives is None:
            natives = []
        if not isinstance(natives, list):
            return None, f"profile-natives-not-a-list:{os.path.basename(prof)}"
        for entry in natives:
            if not isinstance(entry, dict):
                return None, f"profile-native-not-a-table:{os.path.basename(prof)}"
            raw = entry.get("path")
            if not isinstance(raw, str) or not raw:
                return None, f"profile-native-without-path:{os.path.basename(prof)}"
            name = os.path.basename(raw.replace("\\", "/")).lower()
            if name.endswith(".dll"):
                name = name[: -len(".dll")]
            stems.setdefault(name, set()).add(raw)
    return stems, None


def host_path_of(raw):
    """A profile's native path as a host path, or None when it names no host location.

    Wine maps `Z:` to `/`; any other drive letter is not a path this script can follow.
    """
    p = raw.replace("\\", "/")
    if re.match(r"^[A-Za-z]:/", p):
        if p[0] not in "zZ":
            return None
        p = p[2:]
    if not p.startswith("/"):
        return None
    return os.path.realpath(p)


def build_tree_of(raw, own_target):
    """Which checkout built the DLL at profile path `raw`: (`own`|`foreign`|`unknown`, tree).

    Each worktree runs its own sentinel, so a DLL another checkout built must not stale this one.

      1. under this tree's cargo target directory          -> own
      2. a provenance record beside it names `repo_root`   -> own if it is this tree, else foreign
      3. under `<tree>/target/` where `<tree>` holds a
         `Cargo.toml` and is not this tree                 -> foreign
      4. anything else                                      -> unknown

    The caller treats unknown as own.
    """
    path = host_path_of(raw)
    if path is None:
        return "unknown", None
    if path.startswith(own_target + os.sep):
        return "own", REPO_ROOT
    try:
        with open(path + ".provenance.json", encoding="utf-8") as fh:
            recorded = json.load(fh).get("repo_root")
    except (OSError, ValueError, AttributeError):
        recorded = None
    if isinstance(recorded, str) and recorded:
        tree = os.path.realpath(recorded)
        return ("own" if tree == REPO_ROOT else "foreign"), tree
    parts = path.split(os.sep)
    for i in range(len(parts) - 1, 0, -1):
        if parts[i] != "target":
            continue
        tree = os.sep.join(parts[:i]) or os.sep
        if os.path.isfile(os.path.join(tree, "Cargo.toml")):
            return ("own" if tree == REPO_ROOT else "foreign"), tree
    return "unknown", None


def workspace_metadata():
    cargo = shutil.which("cargo")
    if cargo is None:
        cand = os.path.join(os.path.expanduser("~"), ".cargo", "bin", "cargo")
        cargo = cand if os.path.isfile(cand) else None
    if cargo is None:
        return None, "cargo-not-found"
    try:
        proc = subprocess.run(
            [cargo, "metadata", "--no-deps", "--format-version", "1",
             "--manifest-path", os.path.join(REPO_ROOT, "Cargo.toml")],
            cwd=REPO_ROOT,
            capture_output=True,
            timeout=CARGO_TIMEOUT_SECONDS,
        )
    except (OSError, subprocess.SubprocessError):
        return None, "cargo-metadata-failed"
    if proc.returncode != 0:
        return None, "cargo-metadata-nonzero"
    try:
        return json.loads(proc.stdout), None
    except json.JSONDecodeError:
        return None, "cargo-metadata-unparseable"


def crate_map(profiles):
    """(meta, why, pkg_dir, cdylibs, build_scripts). With no cargo metadata `meta` is None and
    `pkg_dir`/`build_scripts` come from a filesystem walk."""
    meta, why = workspace_metadata()
    pkg_dir = {}
    cdylibs = {}
    build_scripts = {}
    if meta is not None:
        for pkg in meta.get("packages", []):
            name = pkg.get("name")
            manifest = pkg.get("manifest_path")
            if not name or not manifest:
                emit("TEARDOWN", "fallback-crate-map-unavailable", "package without name/manifest", profiles)
            pkg_dir[name] = os.path.realpath(os.path.dirname(manifest))
            cdylibs[name] = {
                t.get("name")
                for t in pkg.get("targets", [])
                if "cdylib" in (t.get("crate_types") or [])
            }
            build_scripts[name] = [
                t["src_path"]
                for t in pkg.get("targets", [])
                if "custom-build" in (t.get("kind") or []) and t.get("src_path")
            ]
        if not pkg_dir:
            emit("TEARDOWN", "fallback-crate-map-unavailable", "no workspace packages", profiles)
    else:
        pkg_dir = package_dirs_from_fs()
        build_scripts = {n: [os.path.join(d, "build.rs")] for n, d in pkg_dir.items()}
    return meta, why, pkg_dir, cdylibs, build_scripts


def owner_of(target, pkg_dir):
    """Deepest owning crate, so a nested crate is attributed to itself rather than its parent."""
    owner = None
    owner_dir = ""
    for name, d in pkg_dir.items():
        if target == d or target.startswith(d + os.sep):
            if len(d) > len(owner_dir):
                owner, owner_dir = name, d
    return owner


def answer_if_inert(target, owner, meta, why, pkg_dir, build_scripts, profiles):
    """Emit SKIP for a path no build reads; otherwise return the crates whose build reads it.

    It needs the crate map but never the live profile (a path no build reads stales nothing,
    whatever loaded it), so it is asked before every branch that reasons about the profile,
    including the one where no profile can be discovered. Inert is checked, never assumed:
    `er-invasion-warp-core` embeds `docs/invasion-warp-*.{md,toml}` with `include_str!`.
    """
    inert_top = inert_top_level_of(target)
    if owner is not None or (inert_top is None and not is_doc_file(target)):
        return set()
    files, dirs = build_readers(pkg_dir, build_scripts)
    readers = readers_of(target, files, dirs)
    if readers:
        if meta is None:
            emit(
                "TEARDOWN",
                "fallback-crate-map-unavailable",
                f"build input of {','.join(sorted(readers))}; crate map unavailable: {why}",
                profiles,
            )
        return readers
    if inert_top is not None:
        if meta is None:
            emit("SKIP", "inert-directory",
                 f"{inert_top}/ compiles into no DLL (crate map unavailable: {why})", profiles)
        crate_under = [
            n for n, d in pkg_dir.items()
            if d == os.path.join(REPO_ROOT, inert_top)
            or d.startswith(os.path.join(REPO_ROOT, inert_top) + os.sep)
        ]
        if crate_under:
            emit(
                "TEARDOWN",
                "fallback-inert-dir-holds-crates",
                f"{inert_top}/ is allowlisted as inert but now contains: " + ",".join(sorted(crate_under)),
                profiles,
            )
        emit("SKIP", "inert-directory", f"{inert_top}/ compiles into no DLL", profiles)
    emit(
        "SKIP",
        "inert-documentation",
        f"{os.path.relpath(target, REPO_ROOT)} is prose outside every crate and no build reads it",
        profiles,
    )


# A lone explicit profile `undiscoverable=<why>` stands in for a discovery that found no readable
# profile, so the selftest and scripts/test-live-er-run-signal.py can prove that case with no game.
# `=` because LIVE_ER_RUN_PROFILES_OVERRIDE splits on `:`.
UNDISCOVERABLE_PREFIX = "undiscoverable="


def main():
    target = os.path.realpath(TARGET)

    if MODE == "explicit":
        if len(EXPLICIT_PROFILES) == 1 and EXPLICIT_PROFILES[0].startswith(UNDISCOVERABLE_PREFIX):
            profiles, why = None, EXPLICIT_PROFILES[0][len(UNDISCOVERABLE_PREFIX):]
        else:
            profiles, why = EXPLICIT_PROFILES, None
    else:
        profiles, why = discover_profiles()
    if profiles is None:
        # The loaded set is unknown, but a path no build reads still stales nothing.
        if MODE != "closure":
            meta, meta_why, pkg_dir, _, build_scripts = crate_map([])
            answer_if_inert(target, owner_of(target, pkg_dir), meta, meta_why, pkg_dir, build_scripts, [])
        emit("TEARDOWN", "fallback-profile-undiscoverable", why or "unknown", [])
    if not profiles:
        # Only a bare `classify` reaches here; `check` short-circuits when nothing is live.
        emit("TEARDOWN", "fallback-no-live-profile", "no live me3 profile to classify against", [])

    stems, why = loaded_dll_stems(profiles)
    if stems is None:
        emit("TEARDOWN", "fallback-profile-unreadable", why, profiles)

    # A profile that parses and lists zero natives is determined and safe, unlike rule 3's
    # unreadable one (e.g. ~/Elden/vanilla-nomods.me3).
    if not stems:
        if MODE == "closure":
            # `live_er_run.sh` reads an empty closure as "no crate is at stake".
            sys.exit(0)
        emit("SKIP", "no-natives-in-profile", "live profile loads no native DLL at all", profiles)

    meta, why, pkg_dir, cdylibs, build_scripts = crate_map(profiles)

    # Drop a native only when every loaded copy of it is shown to come from another checkout.
    own_target = os.path.realpath(
        (meta or {}).get("target_directory") or os.path.join(REPO_ROOT, "target")
    )
    foreign = {}
    own_stems = set()
    for stem, raws in stems.items():
        origins = [build_tree_of(raw, own_target) for raw in raws]
        if all(kind == "foreign" for kind, _ in origins):
            foreign[stem] = sorted({tree for _, tree in origins})
        else:
            own_stems.add(stem)
    if foreign:
        if meta is not None:
            workspace_libs = set().union(*cdylibs.values()) if cdylibs else set()
        else:
            workspace_libs = fs_cdylib_names(pkg_dir)
        # A remainder that cannot be shown to be non-workspace DLLs is not excused.
        own_workspace = own_stems if workspace_libs is None else own_stems & workspace_libs
        if not own_workspace:
            if MODE == "closure":
                sys.exit(0)
            emit(
                "SKIP",
                "dlls-built-by-another-tree",
                "live run loads "
                + ",".join(f"{s}.dll from {'|'.join(t)}" for s, t in sorted(foreign.items()))
                + f", not this tree ({REPO_ROOT})",
                profiles,
            )
    stems = own_stems

    owner = owner_of(target, pkg_dir)

    readers = answer_if_inert(target, owner, meta, why, pkg_dir, build_scripts, profiles)

    if meta is None:
        emit("TEARDOWN", "fallback-crate-map-unavailable", why, profiles)

    dir_to_pkg = {v: k for k, v in pkg_dir.items()}
    deps = {}
    for pkg in meta.get("packages", []):
        edges = set()
        for dep in pkg.get("dependencies", []):
            dep_path = dep.get("path")
            if not dep_path:
                continue
            dep_pkg = dir_to_pkg.get(os.path.realpath(dep_path))
            if dep_pkg:
                edges.add(dep_pkg)
        deps[pkg["name"]] = edges

    # Matched by cdylib target name, not package name (see the header).
    loaded_pkgs = {name for name, libs in cdylibs.items() if libs & stems}
    if not loaded_pkgs:
        emit(
            "TEARDOWN",
            "fallback-no-workspace-dll-loaded",
            "live profile loads no DLL this workspace builds: " + ",".join(sorted(stems)),
            profiles,
        )

    # Kept per cdylib as well as unioned, so the logged reason names only the DLL a crate reaches.
    def forward(seed):
        seen = set(seed)
        stack = list(seed)
        while stack:
            cur = stack.pop()
            for nxt in deps.get(cur, ()):
                if nxt not in seen:
                    seen.add(nxt)
                    stack.append(nxt)
        return seen

    per_dll = {p: forward({p}) for p in loaded_pkgs}
    closure = set().union(*per_dll.values())

    # One repo-relative crate directory per line, so a PreToolUse policy
    # (no_source_edit_during_live_run.rego) matches this classifier without a call per path.
    if MODE == "closure":
        for name in sorted(closure):
            d = pkg_dir.get(name)
            if not d:
                continue
            rel = os.path.relpath(d, REPO_ROOT)
            if not rel.startswith(".."):
                print(rel)
        sys.exit(0)

    # A file a crate's build reads counts as that crate's source.
    if readers:
        hit = sorted(readers & closure)
        if hit:
            via = sorted(
                f"{lib}.dll"
                for p, reach in per_dll.items()
                if reach & readers
                for lib in (cdylibs[p] & stems)
            )
            emit(
                "TEARDOWN",
                "build-input-feeds-loaded-dll",
                f"read by the build of pkg={','.join(hit)}, which feeds {','.join(via)}",
                profiles,
            )
        emit(
            "SKIP",
            "build-input-of-unloaded-crate",
            f"read only by the build of pkg={','.join(sorted(readers))}, outside the dependency closure of "
            + ",".join(sorted(stems)),
            profiles,
        )

    if owner is not None:
        if owner in closure:
            via = sorted(
                f"{lib}.dll"
                for p, reach in per_dll.items()
                if owner in reach
                for lib in (cdylibs[p] & stems)
            )
            return emit(
                "TEARDOWN",
                "crate-feeds-loaded-dll",
                f"pkg={owner} feeds {','.join(via)}",
                profiles,
            )
        return emit(
            "SKIP",
            "crate-builds-no-loaded-dll",
            f"pkg={owner} is not in the dependency closure of " + ",".join(sorted(stems)),
            profiles,
        )

    emit(
        "TEARDOWN",
        "fallback-unclassified",
        f"{os.path.relpath(target, REPO_ROOT)} is repo source but belongs to no crate and no inert directory",
        profiles,
    )


main()
PY
}

# The whole decision `check` acts on, as one tab-separated line in the `classify_path` shape:
#
#   Verdict \t branch \t detail \t profiles
#
# Adds the not-repo-source and nothing-live gates to `classify`. Kills and logs nothing. `check`
# acts on it; `verdict` prints it for `.cupcake/signals/live_er_run.sh`, so the PreToolUse guard
# refuses exactly the edits this hook would tear a run down for. Explicit profiles skip the /proc
# liveness gate and stand in for the run.
decide_path() {
  local path="${1:-}"
  shift
  if ! is_repo_source "$path"; then
    printf 'SKIP\tnot-repo-source\toutside the repo or gitignored\t\n'
    return 0
  fi
  if [[ $# -eq 0 && -z "$(list_live)" ]]; then
    printf 'SKIP\tno-live-run\tnothing to invalidate\t\n'
    return 0
  fi
  local line
  line="$(classify_path "$path" "$@")"
  if [[ -z "$line" ]]; then
    printf 'TEARDOWN\tfallback-classifier-crashed\tclassifier produced no verdict\t\n'
    return 0
  fi
  printf '%s\n' "$line"
}

cmd_check() {
  local path="${1:-}"
  local verdict branch detail profiles line
  line="$(decide_path "$path")"
  IFS=$'\t' read -r verdict branch detail profiles <<<"$line"
  if [[ "$branch" == "not-repo-source" ]]; then
    exit 0
  fi
  local rel="${path#"$REPO_ROOT"/}"
  if [[ "$branch" == "no-live-run" ]]; then
    log_event "NOLIVE" "no-live-run" "$rel" "nothing to invalidate" "" ""
    exit 0
  fi
  local live
  live="$(list_live)"

  if [[ "$verdict" != "TEARDOWN" ]]; then
    log_event "SKIP" "$branch" "$rel" "$detail" "$profiles" ""
    exit 0
  fi

  local killed
  killed="$(echo "$live" | awk '{printf "%s%s:%s", (NR>1?",":""), $1, $2}')"
  if teardown; then
    log_event "TEARDOWN" "$branch" "$rel" "$detail" "$profiles" "$killed"
    echo "[er-sentinel] TORE DOWN the live Elden Ring run: '$rel' feeds a DLL that run loaded, so" >&2
    echo "[er-sentinel] anything observed in it would be evidence about a build that no longer" >&2
    echo "[er-sentinel] exists. Rebuild and relaunch." >&2
    echo "[er-sentinel] Reason: $branch -- $detail" >&2
    echo "[er-sentinel] Profiles: ${profiles:--}" >&2
    echo "[er-sentinel] Killed:" >&2
    echo "$live" | prefix_lines >&2
    echo "[er-sentinel] Logged to: $SENTINEL_LOG" >&2
  else
    log_event "TEARDOWN-FAILED" "$branch" "$rel" "$detail" "$profiles" "$killed"
    echo "[er-sentinel] FAILED to tear down the stale run after '$rel' was edited:" >&2
    list_live | prefix_lines >&2
    exit 1
  fi
  exit 0
}

# Claude Code passes the tool payload as JSON on stdin.
cmd_hook() {
  local payload path
  payload="$(cat 2>/dev/null || true)"
  [[ -n "$payload" ]] || exit 0
  path="$(printf '%s' "$payload" | python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(0)
ti = d.get("tool_input") or {}
for key in ("file_path", "notebook_path", "path"):
    v = ti.get(key)
    if isinstance(v, str) and v:
        print(v)
        break
' 2>/dev/null || true)"
  [[ -n "$path" ]] || exit 0
  cmd_check "$path"
}

# SC2317 is a false positive: `cmd_hook` exits, but runs in a pipeline subshell below.
# shellcheck disable=SC2317
selftest() {
  local fails=0
  local tmpdir
  tmpdir="$(mktemp -d)"

  # ---- gate 1: is this a path the repo cares about at all -------------------------------------
  if is_repo_source "$REPO_ROOT/AGENTS.md"; then echo "  ok   tracked file recognised as repo source"; else
    echo "  FAIL tracked file not recognised"; fails=$((fails + 1)); fi
  # A brand new untracked source file counts. The path is never created: a concurrent check.sh
  # stage (check-oracle-singleton-globals.py) lists crates/**/*.rs then reads each, and a file
  # created and removed here made it raise FileNotFoundError (measured 2026-10-08, under strace).
  local newsrc="$REPO_ROOT/crates/.er-sentinel-selftest-new-source.rs"
  if is_repo_source "$newsrc"; then echo "  ok   brand-new untracked source file counts as repo source";
  else echo "  FAIL new source file not recognised (the 2026-08-04 escape)"; fails=$((fails + 1)); fi
  local ignored="$REPO_ROOT/target/.er-sentinel-selftest-ignored"
  mkdir -p "$REPO_ROOT/target" 2>/dev/null || true
  : >"$ignored"
  if is_repo_source "$ignored"; then echo "  FAIL gitignored path treated as repo source"; fails=$((fails + 1));
  else echo "  ok   gitignored/untracked path ignored"; fi
  rm -f "$ignored"
  if is_repo_source "/etc/hostname"; then echo "  FAIL outside-repo path treated as repo source"; fails=$((fails + 1));
  else echo "  ok   outside-repo path ignored"; fi
  if is_repo_source ""; then echo "  FAIL empty path treated as repo source"; fails=$((fails + 1));
  else echo "  ok   empty path ignored"; fi

  # ---- gate 2: does the edit feed a DLL this run loaded ---------------------------------------
  # A synthetic profile stands in for a live run; only its natives' filenames are read.
  local prof="$tmpdir/selftest.me3"
  cat >"$prof" <<'TOML'
profileVersion = "v1"
[[supports]]
game = "eldenring"
[[natives]]
path = '/nonexistent/er_quickload.dll'
[[natives]]
path = '/nonexistent/er_invasion_warp.dll'
[[natives]]
path = '/nonexistent/SeamlessCoop/ersc.dll'
TOML

  local vt_out vt_verdict vt_branch vt_detail
  expect_verdict() {
    local vpath="$1" expected="$2" label="$3" vprof="${4:-$prof}"
    vt_out="$(classify_path "$vpath" "$vprof")"
    IFS=$'\t' read -r vt_verdict vt_branch vt_detail _ <<<"$vt_out"
    if [[ "$vt_verdict" == "$expected" ]]; then
      printf '  ok   %-58s [%s]\n' "$label" "$vt_branch"
    else
      printf '  FAIL %-58s got %s (%s: %s), want %s\n' "$label" "$vt_verdict" "$vt_branch" "$vt_detail" "$expected"
      fails=$((fails + 1))
    fi
  }

  expect_detail() {
    local vpath="$1" want="$2" label="$3"
    vt_out="$(classify_path "$vpath" "$prof")"
    IFS=$'\t' read -r vt_verdict vt_branch vt_detail _ <<<"$vt_out"
    if [[ "$vt_detail" == *"$want"* ]]; then
      printf '  ok   %-58s [%s]\n' "$label" "$vt_detail"
    else
      printf '  FAIL %-58s reason %q does not contain %q\n' "$label" "$vt_detail" "$want"
      fails=$((fails + 1))
    fi
  }

  expect_branch() {
    local vpath="$1" want="$2" label="$3" vprof="${4:-$prof}"
    vt_out="$(classify_path "$vpath" "$vprof")"
    IFS=$'\t' read -r vt_verdict vt_branch vt_detail _ <<<"$vt_out"
    if [[ "$vt_branch" == "$want" ]]; then
      printf '  ok   %-58s [%s %s]\n' "$label" "$vt_verdict" "$vt_branch"
    else
      printf '  FAIL %-58s got %s (%s: %s), want branch %s\n' "$label" "$vt_verdict" "$vt_branch" "$vt_detail" "$want"
      fails=$((fails + 1))
    fi
  }

  echo "  -- must TEAR DOWN --"
  expect_verdict "$REPO_ROOT/crates/er-invasion-warp/src/lib.rs" TEARDOWN "crate builds a loaded DLL"
  expect_verdict "$REPO_ROOT/crates/er-quickload/src/lib.rs" TEARDOWN "product crate builds a loaded DLL"
  # er-invasion-warp-core is not named like er_invasion_warp, which a filename rule would miss.
  expect_verdict "$REPO_ROOT/crates/er-invasion-warp-core/src/lib.rs" TEARDOWN "direct dependency crate of a loaded DLL"
  expect_verdict "$REPO_ROOT/crates/er-game-base/src/lib.rs" TEARDOWN "transitive dependency crate of a loaded DLL"
  expect_verdict "$REPO_ROOT/crates/er-tpf/src/lib.rs" TEARDOWN "deep transitive dependency crate"
  expect_verdict "$REPO_ROOT/crates/er-gfx/Cargo.toml" TEARDOWN "manifest of a crate in the closure"
  # er-quickload does not depend on er-invasion-warp-core, so the reason must not name it.
  expect_detail "$REPO_ROOT/crates/er-invasion-warp-core/src/lib.rs" \
    "pkg=er-invasion-warp-core feeds er_invasion_warp.dll" "reason names only the DLL it reaches"
  # The reason lists DLLs in sorted order; this literal follows the artifact names.
  expect_detail "$REPO_ROOT/crates/er-game-base/src/lib.rs" \
    "feeds er_invasion_warp.dll,er_quickload.dll" "reason names BOTH DLLs a shared crate feeds"
  expect_verdict "$REPO_ROOT/Cargo.toml" TEARDOWN "workspace manifest (unclassified -> fail safe)"
  expect_verdict "$REPO_ROOT/data/effects.json" TEARDOWN "data/ (unclassified -> fail safe)"
  expect_verdict "$REPO_ROOT/third_party/x.c" TEARDOWN "third_party/ (unclassified -> fail safe)"
  local badprof="$tmpdir/broken.me3"
  printf 'this is not = valid toml [[[\n' >"$badprof"
  expect_verdict "$REPO_ROOT/scripts/er-launch-gate.py" TEARDOWN "unparseable profile -> fail safe" "$badprof"
  expect_verdict "$REPO_ROOT/scripts/er-launch-gate.py" TEARDOWN "missing profile -> fail safe" "$tmpdir/absent.me3"
  # The run loads nothing this workspace builds. Asked about a non-inert path, since an inert one
  # answers before this branch.
  local otherprof="$tmpdir/other.me3"
  cat >"$otherprof" <<'TOML'
profileVersion = "v1"
[[natives]]
path = '/nonexistent/SeamlessCoop/ersc.dll'
TOML
  expect_verdict "$REPO_ROOT/data/effects.json" TEARDOWN "no workspace DLL loaded -> fail safe" "$otherprof"
  # A toolchain pin or workspace manifest changes every crate at once.
  expect_verdict "$REPO_ROOT/rust-toolchain.toml" TEARDOWN "rust-toolchain.toml (unclassified -> fail safe)"
  expect_branch "$REPO_ROOT/Cargo.toml" fallback-unclassified "workspace manifest is not prose"
  expect_branch "$REPO_ROOT/new-top-level.rs" fallback-unclassified "new top-level .rs is not prose"
  # Real reads: `er-invasion-warp-core` `include_str!`s this doc and this example config.
  expect_branch "$REPO_ROOT/docs/invasion-warp-second-player-setup.md" build-input-feeds-loaded-dll \
    "docs/*.md a crate include_str!s -> that crate"
  expect_detail "$REPO_ROOT/docs/invasion-warp-second-player-setup.md" \
    "pkg=er-invasion-warp-core, which feeds er_invasion_warp.dll" "reason names the reading crate and its DLL"
  expect_branch "$REPO_ROOT/docs/er-invasion-warp.dll-pool-test.toml" build-input-feeds-loaded-dll \
    "docs/*.toml a crate include_str!s -> that crate"

  echo "  -- must NOT tear down --"
  # Real false teardowns measured 2026-08-04.
  expect_verdict "$REPO_ROOT/scripts/frida-trace-ersc.py" SKIP "scripts/frida-trace-ersc.py (host-side frida)"
  expect_verdict "$REPO_ROOT/scripts/frida-steam-matchmaking-trace.py" SKIP "scripts/frida-steam-matchmaking-trace.py"
  expect_verdict "$REPO_ROOT/scripts/er-launch-gate.py" SKIP "scripts/er-launch-gate.py (pre-launch gate)"
  expect_verdict "$REPO_ROOT/.cupcake/policies/claude/idle_hold.rego" SKIP ".cupcake policy (not code)"
  expect_verdict "$REPO_ROOT/.cupcake/tests/idle_hold_test.rego" SKIP ".cupcake policy test"
  expect_verdict "$REPO_ROOT/docs/plans/world-map-invasion-warp.md" SKIP "docs/"
  expect_branch "$REPO_ROOT/AGENTS.md" inert-documentation "AGENTS.md (repo-root prose)"
  expect_branch "$REPO_ROOT/CLAUDE.md" inert-documentation "CLAUDE.md (repo-root prose)"
  expect_branch "$REPO_ROOT/README.md" inert-documentation "README.md (repo-root prose)"
  expect_branch "$REPO_ROOT/third_party/notes.txt" inert-documentation "plain-text notes outside every crate"
  expect_verdict "$REPO_ROOT/docs/foo.md" SKIP "docs/foo.md"
  expect_verdict "$REPO_ROOT/AGENTS.md" SKIP "AGENTS.md under a foreign-DLL profile" "$otherprof"
  local warpless="$tmpdir/warpless.me3"
  cat >"$warpless" <<'TOML'
profileVersion = "v1"
[[natives]]
path = '/nonexistent/er_quickload.dll'
TOML
  expect_branch "$REPO_ROOT/docs/invasion-warp-second-player-setup.md" build-input-of-unloaded-crate \
    "embedded doc, embedding crate not loaded" "$warpless"
  # `er-duel-rules-core` embeds this fixture in a test.
  expect_branch "$REPO_ROOT/scripts/test-er-duel-rules-bans.json" build-input-of-unloaded-crate \
    "scripts/ fixture a crate embeds, that crate not loaded"
  local nonativeprof="$tmpdir/no-natives.me3"
  cat >"$nonativeprof" <<'TOML'
profileVersion = "v1"
[[supports]]
game = "eldenring"
TOML
  expect_verdict "$REPO_ROOT/crates/er-quickload/src/lib.rs" SKIP "profile with zero natives" "$nonativeprof"

  # ---- which tree built the loaded DLLs -------------------------------------------------------
  # Tree B is a throwaway checkout in $tmpdir; the edit is always in this tree.
  local treeb="$tmpdir/tree-b"
  local rel_dll="target/x86_64-pc-windows-msvc/release"
  mkdir -p "$treeb/$rel_dll" "$tmpdir/staged" "$tmpdir/no-cargo/$rel_dll"
  : >"$treeb/Cargo.toml"
  local treebprof="$tmpdir/tree-b.me3"
  cat >"$treebprof" <<TOML
profileVersion = "v1"
[[natives]]
path = '$treeb/$rel_dll/er_quickload.dll'
[[natives]]
path = '/nonexistent/SeamlessCoop/ersc.dll'
TOML
  expect_branch "$REPO_ROOT/crates/er-quickload/src/lib.rs" dlls-built-by-another-tree \
    "edit here, live DLLs built by tree B" "$treebprof"
  expect_branch "$REPO_ROOT/docs/er-invasion-warp.dll-pool-test.toml" dlls-built-by-another-tree \
    "build-read doc here, live DLLs built by tree B" "$treebprof"
  local winprof="$tmpdir/tree-b-wine.me3" windll="$treeb/$rel_dll/er_quickload.dll"
  printf 'profileVersion = "v1"\n[[natives]]\npath = '"'"'Z:%s'"'"'\n' "${windll//\//\\}" >"$winprof"
  expect_branch "$REPO_ROOT/crates/er-quickload/src/lib.rs" dlls-built-by-another-tree \
    "tree B DLL spelled as a Wine Z: path" "$winprof"
  local ownprof="$tmpdir/own-tree.me3"
  cat >"$ownprof" <<TOML
profileVersion = "v1"
[[natives]]
path = '$REPO_ROOT/$rel_dll/er_quickload.dll'
TOML
  expect_branch "$REPO_ROOT/crates/er-quickload/src/lib.rs" crate-feeds-loaded-dll \
    "edit here, live DLL built by this tree" "$ownprof"
  # Mixed: tree B's quickload drops out, this tree's invasion-warp still counts.
  local mixedprof="$tmpdir/mixed.me3"
  cat >"$mixedprof" <<TOML
profileVersion = "v1"
[[natives]]
path = '$treeb/$rel_dll/er_quickload.dll'
[[natives]]
path = '$REPO_ROOT/$rel_dll/er_invasion_warp.dll'
TOML
  expect_branch "$REPO_ROOT/crates/er-invasion-warp-core/src/lib.rs" crate-feeds-loaded-dll \
    "mixed trees: this tree's DLL still tears down" "$mixedprof"
  expect_detail_with() {
    local vpath="$1" want="$2" label="$3" vprof="$4"
    vt_out="$(classify_path "$vpath" "$vprof")"
    IFS=$'\t' read -r vt_verdict vt_branch vt_detail _ <<<"$vt_out"
    if [[ "$vt_detail" != *"er_quickload.dll"* && "$vt_detail" == *"$want"* ]]; then
      printf '  ok   %-58s [%s]\n' "$label" "$vt_detail"
    else
      printf '  FAIL %-58s reason %q\n' "$label" "$vt_detail"
      fails=$((fails + 1))
    fi
  }
  expect_detail_with "$REPO_ROOT/crates/er-game-base/src/lib.rs" "feeds er_invasion_warp.dll" \
    "mixed trees: reason names only this tree's DLL" "$mixedprof"
  # A staged copy outside any target/: only a provenance `repo_root` can excuse it.
  local stagedprof="$tmpdir/staged.me3"
  cat >"$stagedprof" <<TOML
profileVersion = "v1"
[[natives]]
path = '$tmpdir/staged/er_quickload.dll'
TOML
  printf '{"repo_root": "%s"}\n' "$treeb" >"$tmpdir/staged/er_quickload.dll.provenance.json"
  expect_branch "$REPO_ROOT/crates/er-quickload/src/lib.rs" dlls-built-by-another-tree \
    "staged copy, provenance names tree B" "$stagedprof"
  printf '{"repo_root": "%s"}\n' "$REPO_ROOT" >"$tmpdir/staged/er_quickload.dll.provenance.json"
  expect_branch "$REPO_ROOT/crates/er-quickload/src/lib.rs" crate-feeds-loaded-dll \
    "staged copy, provenance names this tree" "$stagedprof"
  printf '{"package": "er-quickload"}\n' >"$tmpdir/staged/er_quickload.dll.provenance.json"
  expect_verdict "$REPO_ROOT/crates/er-quickload/src/lib.rs" TEARDOWN \
    "staged copy, provenance without repo_root -> fail safe" "$stagedprof"
  rm -f "$tmpdir/staged/er_quickload.dll.provenance.json"
  expect_verdict "$REPO_ROOT/crates/er-quickload/src/lib.rs" TEARDOWN \
    "staged copy, no provenance -> fail safe" "$stagedprof"
  local nocargoprof="$tmpdir/no-cargo.me3"
  cat >"$nocargoprof" <<TOML
profileVersion = "v1"
[[natives]]
path = '$tmpdir/no-cargo/$rel_dll/er_quickload.dll'
TOML
  expect_verdict "$REPO_ROOT/crates/er-quickload/src/lib.rs" TEARDOWN \
    "target/ under no Cargo.toml -> fail safe" "$nocargoprof"
  local cdriveprof="$tmpdir/c-drive.me3"
  printf 'profileVersion = "v1"\n[[natives]]\npath = '"'"'C:\\x\\er_quickload.dll'"'"'\n' >"$cdriveprof"
  expect_verdict "$REPO_ROOT/crates/er-quickload/src/lib.rs" TEARDOWN \
    "non-Z: drive path -> fail safe" "$cdriveprof"
  expect_verdict "$REPO_ROOT/docs/recon/boot-timing.tsv" SKIP "docs/ under a zero-native profile" "$nonativeprof"
  # An inert path answers before any branch that reasons about the profile.
  expect_verdict "$REPO_ROOT/docs/recon/boot-timing.tsv" SKIP "docs/ under a foreign-DLL profile" "$otherprof"
  expect_verdict "$REPO_ROOT/scripts/er-launch-gate.py" SKIP "scripts/ under a foreign-DLL profile" "$otherprof"
  # A game started without me3 leaves no profile; inert paths still answer, the rest fails safe.
  local nome3="undiscoverable=game-live-without-me3"
  expect_branch "$REPO_ROOT/scripts/er-launch-gate.py" inert-directory "scripts/ with a game live without me3" "$nome3"
  expect_branch "$REPO_ROOT/docs/foo.md" inert-directory "docs prose with a game live without me3" "$nome3"
  expect_branch "$REPO_ROOT/AGENTS.md" inert-documentation "AGENTS.md with a game live without me3" "$nome3"
  expect_branch "$REPO_ROOT/crates/er-quickload/src/lib.rs" fallback-profile-undiscoverable \
    "crate source with a game live without me3" "$nome3"
  expect_branch "$REPO_ROOT/docs/er-invasion-warp.dll-pool-test.toml" fallback-profile-undiscoverable \
    "docs/ file a crate embeds, without me3" "$nome3"
  expect_verdict "$REPO_ROOT/.beads/issues.jsonl" SKIP ".beads/ issue data"
  expect_verdict "$REPO_ROOT/.github/workflows/ci.yml" SKIP ".github/ workflow file"
  expect_verdict "$REPO_ROOT/.claude/settings.json" SKIP ".claude/ settings"
  expect_verdict "$REPO_ROOT/tests/pi-continuation-guard.test.ts" SKIP "tests/ (builds no DLL)"
  # Crates that build real DLLs this profile does not load.
  expect_verdict "$REPO_ROOT/crates/er-armament-icons/src/lib.rs" SKIP "crate builds an UNLOADED DLL"
  expect_verdict "$REPO_ROOT/crates/er-input-harness/src/lib.rs" SKIP "input-harness crate not in this profile"
  expect_verdict "$REPO_ROOT/crates/er-telemetry/src/lib.rs" SKIP "telemetry shell not in this profile"
  expect_verdict "$REPO_ROOT/tools/er-param-inspect/src/main.rs" SKIP "host-only tool crate"
  expect_verdict "$REPO_ROOT/crates/soulsformats/src/lib.rs" SKIP "host-only library crate"

  # ---- process matching ------------------------------------------------------------------------
  if printf 'not json' | cmd_hook >/dev/null 2>&1; then echo "  ok   hook tolerates non-JSON stdin";
  else echo "  FAIL hook errored on non-JSON stdin"; fails=$((fails + 1)); fi
  # A copy of bash named `start_protected_game.exe` gets comm `start_protected` and must still
  # match. It is killed by pid, never via teardown, so a live game is untouched. Bash's `read`
  # builtin, not a copied /bin/sleep: on the Ubuntu 26.04 CI runner /bin/sleep is uutils'
  # multicall `coreutils`, which refuses to run under another name (run 42551166377). The FIFO
  # opened read-write makes `read` block; the scan waits until /proc shows the stand-in running.
  local longbin longpid longfifo
  longbin="$tmpdir/start_protected_game.exe"
  longfifo="$tmpdir/stand-in.fifo"
  if cp -f "$BASH" "$longbin" 2>/dev/null && mkfifo "$longfifo" 2>/dev/null; then
    # shellcheck disable=SC2016  # $1 is the stand-in's own argument, expanded by it
    "$longbin" -c 'read -r -t 5 <>"$1"' _ "$longfifo" &
    longpid=$!
    local tries=0 want
    want="$(readlink -f "$longbin")"
    while [[ "$(readlink "/proc/$longpid/exe" 2>/dev/null)" != "$want" ]] && ((tries++ < 100)); do
      read -r -t 0.01 <>"$longfifo" || true
    done
    local seen=0 live_pid
    while read -r live_pid _; do
      [[ "$live_pid" == "$longpid" ]] && seen=1
    done < <(list_live)
    if [[ $seen -eq 1 ]]; then
      echo "  ok   over-length executable name matched despite comm truncation"
    else
      echo "  FAIL over-length executable name not matched (comm truncation regression)"
      fails=$((fails + 1))
    fi
    kill -KILL "$longpid" 2>/dev/null || true
    wait "$longpid" 2>/dev/null || true
  else
    echo "  note comm-truncation case skipped (could not stage a test binary)"
  fi

  if [[ -z "$(list_live)" ]] && teardown; then echo "  ok   teardown no-ops when nothing is live";
  else echo "  note teardown selftest skipped (a run is live)"; fi

  rm -rf "$tmpdir"
  if [[ $fails -eq 0 ]]; then echo "selftest ok"; return 0; fi
  echo "selftest FAILED ($fails)"; return 1
}

case "${1:-hook}" in
  check) shift; cmd_check "${1:-}" ;;
  verdict) shift; decide_path "${1:-}" "${@:2}" ;;
  classify) shift; classify_path "$@" ;;
  closure) shift; classify_path - "$@" ;;
  teardown) if teardown; then echo "[er-sentinel] teardown: verified clean"; else
      echo "[er-sentinel] teardown FAILED" >&2; exit 1; fi ;;
  status) live="$(list_live)"; if [[ -z "$live" ]]; then echo "[er-sentinel] no live run"; else
      echo "[er-sentinel] LIVE:"; echo "$live" | prefix_lines; exit 1; fi ;;
  --selftest) selftest ;;
  hook) cmd_hook ;;
  *) echo "usage: $0 {check <path>|verdict <path> [profile...]|classify <path> [profile...]|teardown|status|--selftest|hook}" >&2; exit 2 ;;
esac
