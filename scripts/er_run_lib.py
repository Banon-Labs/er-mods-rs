"""Shared primitives for the branch-launch pipeline: sleepless waits and run state.

Two rules shape everything here
-------------------------------
1. **No sleeps as synchronization** (`scripts/check-no-timeouts.py`). Readiness is an
   *event*; a timeout is only a safety backstop. So waiting for a log line blocks on inotify
   and waiting for a process to exit blocks on a pidfd -- in both cases `select()` returns
   the instant the thing happens, and the timeout exists solely so a wedged run cannot hang
   a caller forever.
2. **Every agent-facing shell op is capped at 30s.** Callers pass bounds under that; the
   waits below are written so a caller can loop over short bounded waits and stay responsive
   rather than asking for one long one.

This module exists because seven scripts in this directory each grew their own copy of the
same ctypes inotify block. New code in this pipeline uses this one instead of making it
eight.
"""

from __future__ import annotations

import ctypes
import ctypes.util
import errno
import json
import os
import select
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path

# <sys/inotify.h>
IN_MODIFY = 0x0000_0002
IN_CREATE = 0x0000_0100
IN_MOVED_TO = 0x0000_0080
IN_CLOSE_WRITE = 0x0000_0008
DEFAULT_MASK = IN_MODIFY | IN_CREATE | IN_MOVED_TO | IN_CLOSE_WRITE

RUN_STATE_ROOT = Path(
    os.environ.get("ER_RUN_STATE_DIR", Path.home() / ".cache" / "er-me3-runs")
)


class DirectoryWatch:
    """Block until something in `directory` changes, without polling.

    Watches the directory rather than a file: the DLL rotates its logs at startup
    (`<name>.log` -> `<name>.log.prev`), so a watch pinned to an inode would go deaf at
    exactly the moment the interesting run begins.

    Degrades honestly: if inotify is unavailable, `available` is False and `wait()` returns
    immediately, so a caller's own bounded re-check loop still makes progress instead of the
    wait silently blocking forever.
    """

    def __init__(self, directory: Path, mask: int = DEFAULT_MASK) -> None:
        self.directory = Path(directory)
        self.fd = -1
        self._libc = None
        try:
            self._libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
            self._libc.inotify_init1.argtypes = [ctypes.c_int]
            self._libc.inotify_init1.restype = ctypes.c_int
            self._libc.inotify_add_watch.argtypes = [
                ctypes.c_int,
                ctypes.c_char_p,
                ctypes.c_uint32,
            ]
            self._libc.inotify_add_watch.restype = ctypes.c_int
            fd = self._libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
            if fd >= 0:
                if self._libc.inotify_add_watch(fd, os.fsencode(self.directory), mask) < 0:
                    os.close(fd)
                else:
                    self.fd = fd
        except OSError:
            self.fd = -1

    @property
    def available(self) -> bool:
        return self.fd >= 0

    def wait(self, timeout: float) -> bool:
        """Return True if an event arrived, False on timeout. Never sleeps."""
        if self.fd < 0:
            return False
        try:
            ready, _, _ = select.select([self.fd], [], [], max(0.0, timeout))
        except OSError as err:
            if err.errno == errno.EINTR:
                return False
            raise
        if not ready:
            return False
        try:
            os.read(self.fd, 65536)  # drain; callers re-read their own state anyway
        except OSError:
            pass
        return True

    def close(self) -> None:
        if self.fd >= 0:
            os.close(self.fd)
            self.fd = -1

    def __enter__(self) -> DirectoryWatch:
        return self

    def __exit__(self, *_exc) -> None:
        self.close()


class WatchSet:
    """Watch several directories at once, so a caller can tail logs that do not share a parent.

    Lives here rather than in one launcher because more than one tool needs it: a run's crash
    records and the DLL's own logs land in different trees, and a waiter that watches only one of
    them goes deaf to the other.
    """

    def __init__(self, directories) -> None:
        seen: list[Path] = []
        for directory in directories:
            directory = Path(directory)
            if directory not in seen:
                seen.append(directory)
        self.watches = [DirectoryWatch(directory) for directory in seen]

    @property
    def available(self) -> bool:
        return any(watch.available for watch in self.watches)

    def wait(self, timeout: float) -> bool:
        """Return on the first event from any watched directory, or on the timeout.

        One `select` over every inotify fd, not a loop of per-directory waits: waiting on each in
        turn would spend the whole budget on the first quiet directory and never look at the second.
        """
        fds = [watch.fd for watch in self.watches if watch.fd >= 0]
        if not fds:
            return False
        try:
            ready, _, _ = select.select(fds, [], [], max(0.0, timeout))
        except OSError:
            return False
        for fd in ready:
            try:
                os.read(fd, 65536)
            except OSError:
                pass
        return bool(ready)

    def close(self) -> None:
        for watch in self.watches:
            watch.close()

    def __enter__(self) -> "WatchSet":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()


def game_dir() -> Path:
    """The `ELDEN RING/Game` directory: where the game lives and where every loaded DLL logs.

    One owner, because the path is machine-shaped: this repo now runs a native Linux Steam
    install, the retired WSL2 layout put it under `C:\\SteamLibrary`, and a script carrying its
    own copy of either silently resolves to nothing rather than erroring -- which reads as "the
    file is missing" instead of "you looked in the wrong place". `ME3_STEAM_DIR` overrides it,
    the same variable `~/Elden/launch.sh` derives from.
    """
    steam = Path(os.environ.get("ME3_STEAM_DIR", Path.home() / ".local/share/Steam"))
    return steam / "steamapps/common/ELDEN RING/Game"


def installed_game_dir() -> Path:
    """The `ELDEN RING/Game` directory a tool READS game-directory files from.

    `ER_GAME_DIR` wins, then `game_dir()` (`ME3_STEAM_DIR`, then the default Steam root). An
    empty `ER_GAME_DIR` counts as unset: an empty value used as a path resolves against the
    current directory, which is never the game. The launch side (er-run-branch.py,
    er-portrait-batch.py) uses `game_dir()` itself, because the game it starts reads its
    files from there whatever `ER_GAME_DIR` says.
    """
    explicit = os.environ.get("ER_GAME_DIR")
    return Path(explicit) if explicit else game_dir()


def parse_cpu_list(text: str) -> set[int]:
    """A kernel CPU list ("0-3,8,10-15") as a set of CPU numbers."""
    cpus: set[int] = set()
    for part in text.strip().split(","):
        if not part:
            continue
        low, _, high = part.partition("-")
        cpus.update(range(int(low), int(high or low) + 1))
    return cpus


def allowed_cpus() -> set[int]:
    """Every CPU this process's cgroup lets it run on, whatever its current affinity is.

    The nearest cgroup with the cpuset controller decides (`cpuset.cpus.effective`, walking up from
    our own cgroup); with none, every online CPU. `scripts/er-cpu-affinity.sh` is the bash twin.
    """
    try:
        rel = next(
            line[3:].strip()
            for line in Path("/proc/self/cgroup").read_text(encoding="utf-8").splitlines()
            if line.startswith("0::")
        )
    except (OSError, StopIteration):
        rel = ""
    if rel:
        root = Path("/sys/fs/cgroup")
        directory = root / rel.lstrip("/")
        while True:
            try:
                cpus = parse_cpu_list((directory / "cpuset.cpus.effective").read_text(encoding="utf-8"))
            except (OSError, ValueError):
                cpus = set()
            if cpus:
                return cpus
            if directory == root or root not in directory.parents:
                break
            directory = directory.parent
    try:
        return parse_cpu_list(Path("/sys/devices/system/cpu/online").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return set(range(os.cpu_count() or 1))


@contextmanager
def game_cpu_affinity():
    """Start the game inside this block: its process gets every allowed CPU, not ours.

    Measured 2026-12-02: the Claude Code process runs pinned to CPUs 6,7,14,15 so agent runs stay on
    few cores, and the game inherited that. Wine then refuses any SetThreadAffinityMask mask that is
    not a subset of the process mask while reporting 16 CPUs (scripts/proton-affinity-probe.rs),
    Wwise's thread creation (1.17.2 0x14228bcc3 / 0x1422a55b2) fails, MOSoundManager::Initialize
    fails and the game asserts at MoWwiseMan.cpp line 0x373 about 9 s in. The same launch under
    `taskset -c 0-15` booted (run br-20261202-165344-ba61).

    Widens only the calling thread (Linux affinity is per thread; pid 0 means the caller) and puts
    its mask back on exit, so this script keeps its own narrow mask and no other thread is touched.
    A child forked inside the block inherits the wide mask. Thread-safe, unlike a `preexec_fn`.
    """
    previous = os.sched_getaffinity(0)
    os.sched_setaffinity(0, allowed_cpus())
    try:
        yield
    finally:
        os.sched_setaffinity(0, previous)


def process_alive(pid: int) -> bool:
    """True if `pid` exists and is not a zombie. Reads /proc rather than shelling out.

    `pgrep` is deliberately avoided: it embeds the target name in its own command line, so it
    matches itself and trips this repo's guard.
    """
    if pid <= 0:
        return False
    try:
        status = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return False
    # "pid (comm) state ..." -- comm can contain spaces and parens, so split on the last ')'.
    try:
        return status[status.rindex(")") + 1 :].split()[0] != "Z"
    except (ValueError, IndexError):
        return False


GAME_PROCESS_NAMES = ("eldenring.exe",)


def find_game_pids(names: tuple[str, ...] = GAME_PROCESS_NAMES) -> list[int]:
    """PIDs of the running game, found by reading /proc directly.

    Deliberately not `pgrep`: `pgrep -f eldenring.exe` puts the pattern in its own command
    line and so matches itself, and this repo's guard blocks the bare form outright. Reading
    /proc has neither problem and costs nothing.

    Matches `comm` (truncated to 15 bytes by the kernel, so `eldenring.exe` fits) and, for
    Proton's wrapper processes, the full command line.
    """
    found = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            comm = (entry / "comm").read_text(encoding="utf-8", errors="replace").strip()
            if any(comm.lower() == name.lower() for name in names):
                found.append(int(entry.name))
                continue
            cmdline = (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(
                "utf-8", errors="replace"
            )
        except (OSError, ValueError):
            continue
        lowered = cmdline.lower()
        if any(name.lower() in lowered for name in names):
            found.append(int(entry.name))
    return found


def game_pid() -> int | None:
    """The Linux pid of `eldenring.exe`, or `None`.

    Stricter than [`find_game_pids`] on purpose. That one also matches a full command line, which
    catches me3's launcher because its argv names the game; this one matches `comm` exactly, so the
    pid it returns is the game process itself. Anything that will read the game's memory needs this
    one, because a read against the launcher resolves to rubble rather than failing.

    Wine reports the Windows executable name in `comm`; the `exe` symlink points at
    wine64-preloader for every Windows process in the prefix, so `comm` is the discriminator.
    """
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            if (entry / "comm").read_text(encoding="utf-8").strip() == "eldenring.exe":
                return int(entry.name)
        except OSError:
            continue
    return None


def pids_by_comm(name: str) -> list[int]:
    """Every pid whose `comm` is exactly `name`, ascending.

    The exact-name form of [`game_pid`] for a tool that takes the process name as an argument.
    """
    found: list[int] = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            if (entry / "comm").read_text(encoding="utf-8", errors="replace").strip() == name:
                found.append(int(entry.name))
        except OSError:
            continue
    return sorted(found)


def find_pid_by_name(name: str) -> int | None:
    """The first pid whose `comm` matches `name`, allowing for the kernel's 15-byte truncation.

    `comm` is cut to 15 bytes, so a longer name is matched on its prefix: "eldenring.exe" fits and
    matches exactly, while a longer executable name still resolves. Case does not matter. For the
    game itself prefer [`game_pid`], whose exact match cannot land on a launcher.
    """
    want = name.lower()
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/comm", encoding="utf-8", errors="replace") as handle:
                comm = handle.read().strip().lower()
        except OSError:
            continue
        if comm and (comm == want or want.startswith(comm) or comm.startswith(want[:15])):
            return int(entry)
    return None


# ---------------------------------------------------------------------------------------------
# /proc reads of another process: maps, threads, stacks, memory
#
# Every helper here is a read through /proc. Nothing attaches, injects, stops a thread or writes,
# which is why the live-game tools use these instead of Frida: `frida.attach()` on this Wine
# target can kill the session it was meant to inspect (bd
# `frida-attach-kills-wine-eldenring-use-proc-mem-2026-08-12`).
# ---------------------------------------------------------------------------------------------


def memory_regions(pid: int) -> list[tuple[int, int, str, str]]:
    """`/proc/<pid>/maps` as `(start, end, perms, path)`, in map order.

    `path` is the rest of the line after the inode, which is empty for an anonymous mapping. Under
    Wine a PE image maps anonymously too, so an empty path does not mean "not code". Raises
    `OSError` when the maps file cannot be read: a caller that wants an empty list catches it.
    """
    out: list[tuple[int, int, str, str]] = []
    with open(f"/proc/{pid}/maps", encoding="utf-8", errors="replace") as handle:
        for line in handle:
            parts = line.rstrip("\n").split(maxsplit=5)
            if len(parts) < 5:
                continue
            low, _, high = parts[0].partition("-")
            try:
                start, end = int(low, 16), int(high, 16)
            except ValueError:
                continue
            out.append((start, end, parts[1], parts[5] if len(parts) > 5 else ""))
    return out


def read_bytes(pid: int, address: int, size: int) -> bytes | None:
    """`size` bytes at `address` in `pid`, or `None` when any of them is not mapped.

    Buffering is off: a buffered reader reads ahead past the requested window into an unmapped
    neighbouring page and turns a good read into an error. A short read is refused rather than
    returned, so a caller never parses half a structure.
    """
    try:
        with open(f"/proc/{pid}/mem", "rb", 0) as mem:
            mem.seek(address)
            data = mem.read(size)
    except (OSError, ValueError, OverflowError):
        return None
    return data if data and len(data) == size else None


# How much of a region one `scan_qword` read takes. Large enough that a heap scan is a few hundred
# reads, small enough that one unreadable page costs at most this much of the scan.
SCAN_CHUNK = 1 << 20


def scan_qword(
    pid: int,
    value: int,
    regions: list[tuple[int, int, str]],
    limit: int,
    low: int = 0,
) -> tuple[list[tuple[int, str]], bool]:
    """Every 8-aligned address in `regions` holding the qword `value`, as `(address, label)`.

    `regions` is `(start, end, label)`; the caller picks them (heap only, or images too) and the
    label comes back beside each hit. Addresses below `low` are skipped, which keeps a vtable's own
    slot in the mapped image from being reported as an instance. Returns `(hits, capped)`, where
    `capped` says the scan stopped at `limit` hits. A chunk that cannot be read is skipped, not
    fatal: one guard page must not end a heap scan.
    """
    needle = value.to_bytes(8, "little")
    hits: list[tuple[int, str]] = []
    with open(f"/proc/{pid}/mem", "rb", 0) as mem:
        for start, end, label in regions:
            if end <= low:
                continue
            address = max(start, low)
            while address < end:
                size = min(SCAN_CHUNK, end - address)
                try:
                    mem.seek(address)
                    buf = mem.read(size)
                except (OSError, ValueError, OverflowError):
                    address += size
                    continue
                if not buf:
                    address += size
                    continue
                offset = buf.find(needle)
                while offset != -1:
                    if (address + offset) % 8 == 0:
                        hits.append((address + offset, label))
                        if len(hits) >= limit:
                            return hits, True
                    offset = buf.find(needle, offset + 1)
                address += size
    return hits, False


def live_threads(pid: int) -> list[str]:
    """`/proc/<pid>/task/<tid>` paths whose thread is not a zombie, sorted."""
    out = []
    for task in sorted(Path(f"/proc/{pid}/task").glob("*")):
        try:
            if task.joinpath("stat").read_text(encoding="utf-8").split()[2] != "Z":
                out.append(str(task))
        except (OSError, IndexError):
            continue
    return out


def open_process_memory(pid: int):
    """A read-only, unbuffered `mem` handle for `pid`, opened through a live thread, or `None`.

    `/proc/<pid>/mem` is the thread-group leader's, and once the leader is a zombie that open fails
    with ESRCH while the process is alive and its other threads are readable. That is the state the
    wedge tools exist to inspect: measured 2026-08-29, the game's main thread exited ~12 s into boot
    and left 81 live threads behind a `Z` leader. Every thread shares one address space, so any live
    thread's handle reads the same memory.
    """
    for task in live_threads(pid):
        try:
            return open(f"{task}/mem", "rb", 0)  # noqa: SIM115 -- caller closes
        except OSError:
            continue
    return None


def thread_syscall(pid: int, tid: int | str) -> dict:
    """Decode `/proc/<pid>/task/<tid>/syscall` into `state`, and `nr`, `args`, `sp`, `pc`.

    The file is `nr arg0..arg5 sp pc` for a thread blocked in a syscall, `-1 sp pc` for one that is
    stopped outside a syscall, and the literal `running` for one on a CPU in userspace, which has no
    stack pointer to give. `state` is `blocked`, `running`, `unparsed`, `unreadable`, or `gone` when
    the thread no longer exists; `sp` and `pc` are present (possibly `None`) in every state.
    """
    try:
        with open(f"/proc/{pid}/task/{tid}/syscall", encoding="utf-8", errors="replace") as handle:
            raw = handle.read(512).strip()
    except FileNotFoundError:
        return {"raw": None, "state": "gone", "sp": None, "pc": None}
    except OSError:
        return {"raw": None, "state": "unreadable", "sp": None, "pc": None}
    return parse_thread_syscall(raw)


def parse_thread_syscall(raw: str) -> dict:
    """The decoding half of [`thread_syscall`], on the file's text, so it can be tested offline."""
    if raw == "running":
        return {"raw": raw, "state": "running", "sp": None, "pc": None}
    parts = raw.split()
    try:
        nr = int(parts[0])
    except (ValueError, IndexError):
        return {"raw": raw, "state": "unparsed", "sp": None, "pc": None}
    if len(parts) < 3:
        return {"raw": raw, "state": "unparsed", "nr": nr, "sp": None, "pc": None}
    try:
        sp = int(parts[-2], 16)
        pc = int(parts[-1], 16)
        args = [int(x, 16) for x in parts[1:-2]]
    except ValueError:
        return {"raw": raw, "state": "unparsed", "nr": nr, "sp": None, "pc": None}
    return {"raw": raw, "state": "blocked", "nr": nr, "args": args, "sp": sp, "pc": pc}


def stack_qwords(buf: bytes):
    """`(offset, value)` for every whole qword of a stack window read from a thread's SP.

    The last qword is left out when the window ends exactly on it, as every stack scanner here has
    always done (`range(0, len - 8, 8)`), so their outputs stay comparable.
    """
    for offset in range(0, len(buf) - 8, 8):
        yield offset, int.from_bytes(buf[offset : offset + 8], "little")


# The base the game image is mapped at. Elden Ring's preferred base is honoured under Proton --
# every `/proc/<pid>/maps` for `eldenring.exe` on this target opens with a `140000000-` span, which
# is also the identity test `scripts/er-find-seamless-osm.py` uses to tell the game apart from the
# me3 launcher, whose argv names `eldenring.exe` too. It is read back out of the maps rather than
# assumed, so a build that ever did relocate answers "cannot tell" instead of reading rubble.
GAME_PREFERRED_IMAGE_BASE = 0x140000000

# The one game build these scripts read: eldenring.exe FileVersion 2.7.2.0, whose PE header
# `TimeDateStamp` is this. `eldenring-deobf-1.17.2.bin` carries the same stamp, and a live 2.7.2.0
# game read the same one on 2026-10-22. The walk asks the running process for its stamp and refuses
# any other build, since every address below belongs to this one.
GAME_TIME_DATE_STAMP = 0x6AABF7E7

# `WorldChrMan`, the singleton the game builds when a world loads, as a 2.7.2.0 rva.
#
# Measured in `eldenring-deobf-1.17.2.bin` (flat image, VA = 0x140000000 + offset): 2475
# `mov r64, qword ptr [rip + disp32]` instructions in `.text` load `0x143d6d018`, and 238 of them are
# followed at once by a read of `[reg + 0x1e508]`, the game performing this exact walk.
# `world_chr_man_in_image` below re-reads both numbers out of the image. Measured live on 2026-10-22
# in a world: `0x143d6d018` held a `WorldChrMan` whose `+0x1e508` was a player.
#
# It lives here rather than in either caller because two scripts gate on it. A constant copied into
# a second file is a constant that goes stale in one of them silently, and the failure it produces
# -- an address that resolves to something that is not a world -- reads as an empty world forever
# rather than as a wrong address.
WORLD_CHR_MAN_GLOBAL_RVA = 0x3D6D018

# What `world_chr_man_in_image` expects to find, measured 2026-10-23.
WORLD_CHR_MAN_IMAGE_LOADS = 2475
WORLD_CHR_MAN_IMAGE_MAIN_PLAYER_WALKS = 238
# The image the constants were measured on, a gitignored file at the repo root.
GAME_IMAGE_NAME = "eldenring-deobf-1.17.2.bin"

# `WorldChrMan::mainPlayerIns`, the local player inside that singleton. A struct offset, so nothing
# would notice the day it moves except the image check: on 2.7.2.0 it is the offset 238 of the
# `WorldChrMan` loads above read next, which `world_chr_man_in_image` counts.
WORLD_CHR_MAN_MAIN_PLAYER_OFFSET = 0x1E508

# What a qword has to look like to be an object pointer at all. The canonical-address split puts
# every user-mode pointer on x86-64 below `1 << 47`, and nothing the game allocates lives in the
# first 64 KB. A value outside this range means the address resolution is wrong, which is a
# different answer from "no player exists" and has to stay distinguishable from it.
MIN_OBJECT_POINTER = 0x1_0000
MAX_OBJECT_POINTER = 1 << 47

# How long the world-read selftest's own child gets to die after it is killed. A backstop on a reap,
# not a budget: the child is a python interpreter blocked on `stdin` and it goes immediately.
SELFTEST_CHILD_REAP_SECONDS = 5


def game_image_base(pid: int) -> int | None:
    """Where `eldenring.exe` is mapped in `pid`, or `None` when the image is not there.

    Wine gives a PE mapping no backing filename, so the span is recognised by its address: the game
    image is the one that starts at its preferred base. Answering `None` when that span is absent
    keeps a read off a process whose layout this script cannot account for.
    """
    try:
        maps = Path(f"/proc/{pid}/maps").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    for line in maps.splitlines():
        span = line.split(maxsplit=1)[0]
        low, _, high = span.partition("-")
        try:
            start = int(low, 16)
            end = int(high, 16)
        except ValueError:
            continue
        if start == GAME_PREFERRED_IMAGE_BASE and end > start:
            return start
    return None


def read_qword(pid: int, address: int) -> int | None:
    """One 8-byte read out of a live process, or `None` when the address is not mapped.

    The mechanism `scripts/er-live-fields.py` documents: `/proc/<pid>/mem` opened read-only and
    seeked. Nothing is injected, no thread is suspended and no code runs inside the game, so this
    cannot disturb a session the way an attach can. Buffering is off because a buffered reader would
    read ahead past the requested qword into an unmapped neighbouring page and turn a good read into
    an error.
    """
    if not MIN_OBJECT_POINTER <= address < MAX_OBJECT_POINTER:
        return None
    data = read_bytes(pid, address, 8)
    return None if data is None else int.from_bytes(data, "little")


def image_time_date_stamp(pid: int, base: int) -> int | None:
    """The PE `TimeDateStamp` of the image mapped at `base` in `pid`, or `None` when the header is
    not there to read: `e_lfanew` at `+0x3c`, then `+8` past the `PE\\0\\0` signature."""
    lfanew = read_qword(pid, base + 0x3C)
    if lfanew is None:
        return None
    lfanew &= 0xFFFF_FFFF
    signature = read_qword(pid, base + lfanew)
    stamp = read_qword(pid, base + lfanew + 8)
    if signature is None or stamp is None or signature & 0xFFFF_FFFF != 0x4550:
        return None
    return stamp & 0xFFFF_FFFF


def player_in_a_world_at(pid: int, base: int) -> tuple[bool | None, str]:
    """Walk `WorldChrMan -> mainPlayerIns` in `pid`, given where the image sits.

    The verdict is deliberately three-valued. `True` and `False` both mean the walk completed;
    `None` means it could not be made -- an unmapped address, a refused read, or a qword that is not
    a pointer at all -- and that is a different refusal from "there is no player", because one says
    the game has no world yet and the other says this script cannot see.

    `base` is a parameter rather than a lookup so the selftest can point the same walk at a planted
    chain in a child process and exercise the arithmetic, the read and all three verdicts.

    The PE header at `base` must carry `GAME_TIME_DATE_STAMP`; a header that reads as any other
    build is refused, since the address would be a guess. A header that cannot be read at all --
    the selftest's planted chain has none -- is walked with the 2.7.2.0 rva.
    """
    stamp = image_time_date_stamp(pid, base)
    if stamp is not None and stamp != GAME_TIME_DATE_STAMP:
        return None, (
            f"the image at 0x{base:x} in pid {pid} is not eldenring.exe 2.7.2.0 (PE TimeDateStamp "
            f"0x{stamp:x}, want 0x{GAME_TIME_DATE_STAMP:x}), so it has no known WorldChrMan address"
        )
    address = base + WORLD_CHR_MAN_GLOBAL_RVA
    world = read_qword(pid, address)
    if world is None:
        return None, f"WorldChrMan at 0x{address:x} could not be read in pid {pid}"
    if world == 0:
        return False, f"WorldChrMan at 0x{address:x} is null -- no world is loaded"
    if not MIN_OBJECT_POINTER <= world < MAX_OBJECT_POINTER:
        return None, (
            f"WorldChrMan at 0x{address:x} reads 0x{world:x}, which is not an object pointer -- "
            "the address resolution is wrong, not the world"
        )
    player_slot = world + WORLD_CHR_MAN_MAIN_PLAYER_OFFSET
    player = read_qword(pid, player_slot)
    if player is None:
        return None, (
            f"WorldChrMan is 0x{world:x} but its mainPlayerIns at 0x{player_slot:x} could not "
            "be read"
        )
    if player == 0:
        return False, f"WorldChrMan 0x{world:x} holds no mainPlayerIns -- no player in a world"
    if not MIN_OBJECT_POINTER <= player < MAX_OBJECT_POINTER:
        return None, (
            f"mainPlayerIns at 0x{player_slot:x} reads 0x{player:x}, which is not an object pointer"
        )
    return True, f"WorldChrMan 0x{world:x} -> mainPlayerIns 0x{player:x}"


def player_in_a_world(pid: int) -> tuple[bool | None, str]:
    """The same walk, against the image base found in `pid`'s own maps."""
    base = game_image_base(pid)
    if base is None:
        return None, (
            f"pid {pid} has no game image mapped at 0x{GAME_PREFERRED_IMAGE_BASE:x}, so no "
            "address in it can be resolved"
        )
    return player_in_a_world_at(pid, base)


def game_image_path() -> Path | None:
    """The 2.7.2.0 flat image, or None when it is not on this machine.

    `ER_DEOBF_BIN_1172` overrides, the variable the build's prologue pins read for this same
    image. `ER_DEOBF_BIN` is deliberately not read: the other image helpers take it to point at an
    older build, and a check that only means anything on 2.7.2.0 must not follow it there. The
    name (the override, or `GAME_IMAGE_NAME`) is looked up as given, then at the repo root, then
    from a linked worktree at the main checkout: the image is gitignored, and git never copies a
    gitignored file into a worktree.
    """
    name = os.environ.get("ER_DEOBF_BIN_1172") or GAME_IMAGE_NAME
    given = Path(name)
    if given.is_absolute():
        return given if given.is_file() else None
    repo = Path(__file__).resolve().parent.parent
    candidates = [given, repo / given]
    git = repo / ".git"
    if git.is_file():
        # A worktree's `.git` names its private git dir, whose `commondir` leads to the main one.
        text = git.read_text(encoding="utf-8", errors="replace").strip()
        if text.startswith("gitdir:"):
            private = Path(text.split(":", 1)[1].strip())
            common = private / "commondir"
            if common.is_file():
                main_git = (private / common.read_text(encoding="utf-8").strip()).resolve()
                candidates.append(main_git.parent / given)
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return None


def world_chr_man_in_image(image: Path | None = None) -> tuple[bool | None, str]:
    """Re-read `WORLD_CHR_MAN_GLOBAL_RVA` out of the 2.7.2.0 image it was measured on.

    Three things must hold: the image carries `GAME_TIME_DATE_STAMP`, `.text` holds exactly
    `WORLD_CHR_MAN_IMAGE_LOADS` rip-relative qword loads of the global, and exactly
    `WORLD_CHR_MAN_IMAGE_MAIN_PLAYER_WALKS` of them are followed within 8 bytes by the
    `WORLD_CHR_MAN_MAIN_PLAYER_OFFSET` displacement. A constant edited to a neighbouring global, or
    an image of another build, fails one of them. A missing image is reported as unchecked rather
    than as a pass: these scripts also run where the image is not.
    """
    import re
    import struct

    image = image or game_image_path()
    if image is None:
        wanted = os.environ.get("ER_DEOBF_BIN_1172") or GAME_IMAGE_NAME
        return None, f"{wanted} is not here, so the WorldChrMan rva went unchecked"
    # Imported here, not at the top: this module is copied alone into test fixtures
    # (test-pre-push-authorized-teardown.sh), and only this check reads an image. Its callers put
    # scripts/ on sys.path to import this module, which is what finds pe_image too.
    import pe_image

    data = image.read_bytes()
    try:
        pe = pe_image.PeImage(data, image)
    except pe_image.PeError as err:
        return False, str(err)
    if pe.timestamp != GAME_TIME_DATE_STAMP:
        return False, f"{image.name} has PE TimeDateStamp 0x{pe.timestamp:x}, not 0x{GAME_TIME_DATE_STAMP:x}"
    # The first section is `.text`; it is scanned to its virtual end.
    text_rva, text_size = pe.sections[0].rva, pe.sections[0].vsize
    text = data[: text_rva + text_size]
    target = GAME_PREFERRED_IMAGE_BASE + WORLD_CHR_MAN_GLOBAL_RVA
    walk = struct.pack("<I", WORLD_CHR_MAN_MAIN_PLAYER_OFFSET)
    loads = walks = 0
    # REX.W (with or without REX.R) `8b`, mod 00 r/m 101: `mov r64, qword ptr [rip + disp32]`.
    for match in re.finditer(rb"[\x48\x4c]\x8b[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]", text):
        at = match.start()
        if at < text_rva:
            continue
        end = at + 7
        if GAME_PREFERRED_IMAGE_BASE + end + struct.unpack_from("<i", text, at + 3)[0] != target:
            continue
        loads += 1
        if walk in text[end : end + 8]:
            walks += 1
    detail = (
        f"0x{target:x}: {loads} loads in {image.name}, {walks} followed by "
        f"+0x{WORLD_CHR_MAN_MAIN_PLAYER_OFFSET:x}"
    )
    if (loads, walks) != (WORLD_CHR_MAN_IMAGE_LOADS, WORLD_CHR_MAN_IMAGE_MAIN_PLAYER_WALKS):
        return False, (
            f"{detail}; measured {WORLD_CHR_MAN_IMAGE_LOADS} and "
            f"{WORLD_CHR_MAN_IMAGE_MAIN_PLAYER_WALKS}"
        )
    return True, detail


def world_read_selftest() -> list[tuple[str, bool]]:
    """Exercise the live-read witness end to end against a planted chain in a child process.

    Shared rather than duplicated: both `scripts/er-frida-up.py` and
    `scripts/er-frida-when-world.py` gate on this walk, and a second copy of the coverage is a
    second copy that can drift out of step with the constants above.

    A child is the target rather than this process, so the real cross-process read is what runs
    rather than a same-process shortcut that would pass for the wrong reason. The child plants three
    `WorldChrMan` slots -- one reaching a player, one reaching a world with no player, one null --
    and the walk is pointed at each by handing it a base that puts `WORLD_CHR_MAN_GLOBAL_RVA` on
    that slot. That covers the arithmetic, the read, and all three verdicts.

    What it cannot cover is the game: the offsets themselves are ground-truthed statically against
    the deobfuscated images, and whether they still name a live `WorldChrMan` is only settled by a
    read of a running `eldenring.exe`.
    """
    import subprocess
    import sys

    child_source = (
        "import ctypes, struct, sys\n"
        f"world_with = ctypes.create_string_buffer({WORLD_CHR_MAN_MAIN_PLAYER_OFFSET + 0x10})\n"
        f"world_without = ctypes.create_string_buffer({WORLD_CHR_MAN_MAIN_PLAYER_OFFSET + 0x10})\n"
        "player = ctypes.create_string_buffer(64)\n"
        f"struct.pack_into('<Q', world_with, {WORLD_CHR_MAN_MAIN_PLAYER_OFFSET},"
        " ctypes.addressof(player))\n"
        "slots = ctypes.create_string_buffer(24)\n"
        "struct.pack_into('<Q', slots, 0, ctypes.addressof(world_with))\n"
        "struct.pack_into('<Q', slots, 8, ctypes.addressof(world_without))\n"
        "struct.pack_into('<Q', slots, 16, 0)\n"
        "print(ctypes.addressof(slots), flush=True)\n"
        "sys.stdin.readline()\n"
    )
    child = subprocess.Popen(
        [sys.executable, "-c", child_source],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )
    results: list[tuple[str, bool]] = []
    try:
        line = child.stdout.readline().strip() if child.stdout else ""
        if not line.isdigit():
            return [(f"the selftest child reported an address (got {line!r})", False)]
        slots = int(line)
        cases = [
            ("a planted mainPlayerIns reads as a player in a world", slots, True),
            ("a planted null mainPlayerIns reads as no player", slots + 8, False),
            ("a null WorldChrMan reads as no world", slots + 16, False),
            # Well above anything this child maps, so the read is refused rather than answered.
            ("an unmapped WorldChrMan answers `cannot tell`, not `no player`", 1 << 46, None),
        ]
        for label, slot, want in cases:
            verdict, detail = player_in_a_world_at(child.pid, slot - WORLD_CHR_MAN_GLOBAL_RVA)
            results.append((f"{label} -- {detail}", verdict is want))
    finally:
        child.kill()
        child.wait(timeout=SELFTEST_CHILD_REAP_SECONDS)
    return results


def wait_for_exit(pid: int, timeout: float) -> bool:
    """Block until `pid` exits or `timeout` elapses. Returns True if it exited.

    Uses a pidfd so the wait is edge-triggered on the actual exit, with no polling and no
    requirement that the caller be the process's parent -- which matters here, because the
    reaper deliberately is not.
    """
    if not process_alive(pid):
        return True
    try:
        pidfd = os.pidfd_open(pid, 0)
    except (OSError, AttributeError):
        # No pidfd: fall back to a liveness re-check, which the caller's loop drives.
        return not process_alive(pid)
    try:
        ready, _, _ = select.select([pidfd], [], [], max(0.0, timeout))
        return bool(ready)
    except OSError as err:
        if err.errno == errno.EINTR:
            return not process_alive(pid)
        raise
    finally:
        os.close(pidfd)


@dataclass
class RunState:
    """What a launched run left behind, and what has to be undone when it ends.

    Written before the launch and consumed by whoever gets there first -- the detached
    reaper on a clean exit, or the next invocation's garbage collection if the reaper never
    ran (SIGKILL, reboot, the stale-run sentinel tearing the game down from a hook). The
    cleanup is therefore idempotent by construction: it is a list of paths to remove, and
    removing an absent path is success.
    """

    run_id: str
    pid: int = 0
    profile: str = ""
    remove_paths: list[str] = field(default_factory=list)
    meta: dict = field(default_factory=dict)

    @property
    def directory(self) -> Path:
        return RUN_STATE_ROOT / self.run_id

    @property
    def state_file(self) -> Path:
        return self.directory / "run.json"

    def save(self) -> None:
        self.directory.mkdir(parents=True, exist_ok=True)
        payload = {
            "run_id": self.run_id,
            "pid": self.pid,
            "profile": self.profile,
            "remove_paths": self.remove_paths,
            "meta": self.meta,
        }
        tmp = self.state_file.with_suffix(".tmp")
        tmp.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
        tmp.replace(self.state_file)  # atomic: a torn state file is an uncleanable run

    @classmethod
    def load(cls, state_file: Path) -> RunState | None:
        try:
            payload = json.loads(state_file.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return None
        return cls(
            run_id=payload.get("run_id", state_file.parent.name),
            pid=int(payload.get("pid", 0)),
            profile=payload.get("profile", ""),
            remove_paths=list(payload.get("remove_paths", [])),
            meta=dict(payload.get("meta", {})),
        )

    def cleanup(self) -> list[str]:
        """Remove everything this run staged. Returns what was actually removed.

        What the run wrote is not staged and is never removed. The same directory now holds the
        run's evidence -- me3's output, and every DLL log/telemetry file redirected here at launch
        so the next launch cannot overwrite it the way a game-directory log is overwritten. Only
        the explicit `remove_paths` (profile, sidecar, closure/save inputs) and `run.json` go.

        The `rmdir` below therefore removes the directory only in the one case where that is
        correct: a run that produced nothing at all. It fails harmlessly on a directory holding
        evidence, which is the normal outcome and the whole point.
        """
        removed: list[str] = []
        for raw in self.remove_paths:
            path = Path(raw)
            try:
                path.unlink()
                removed.append(raw)
            except FileNotFoundError:
                continue
            except OSError:
                continue
        try:
            self.state_file.unlink()
        except OSError:
            pass
        try:
            self.directory.rmdir()  # empty-only; a run with artifacts keeps its directory
        except OSError:
            pass
        return removed


def all_run_states(root: Path = RUN_STATE_ROOT) -> list[RunState]:
    if not root.is_dir():
        return []
    states = []
    for state_file in sorted(root.glob("*/run.json")):
        state = RunState.load(state_file)
        if state is not None:
            states.append(state)
    return states


def collect_dead_runs(root: Path = RUN_STATE_ROOT) -> list[tuple[str, list[str]]]:
    """Clean up after every run whose process is gone. Returns [(run_id, removed paths)].

    This -- not the reaper -- is what makes cleanup a guarantee. The reaper is the fast path
    and can be killed; this runs at the start of every launch, so a leftover survives at most
    until the next one.
    """
    collected = []
    for state in all_run_states(root):
        if state.pid and process_alive(state.pid):
            continue
        collected.append((state.run_id, state.cleanup()))
    return collected


def selftest() -> int:
    """Exercise every primitive, including that the waits return on the event not the timeout."""
    import subprocess
    import tempfile
    import time

    ok = True

    def check(condition: bool, label: str) -> None:
        nonlocal ok
        if not condition:
            ok = False
        print(("  ok   " if condition else "  FAIL ") + label)

    check(process_alive(os.getpid()), "process_alive sees our own pid")
    check(not process_alive(999_999_999), "process_alive rejects a nonexistent pid")

    with tempfile.TemporaryDirectory() as raw:
        directory = Path(raw)
        with DirectoryWatch(directory) as watch:
            check(watch.available, "inotify watch initialises")
            check(not watch.wait(0.05), "wait() times out cleanly when nothing happens")
            (directory / "evidence.log").write_text("x", encoding="utf-8")
            started = time.monotonic()
            check(watch.wait(5.0), "wait() returns on a real file event")
            check(
                time.monotonic() - started < 1.0,
                "the file wait returned on the EVENT, not by exhausting its cap",
            )

    child = subprocess.Popen(["/bin/true"])
    started = time.monotonic()
    check(wait_for_exit(child.pid, 5.0), "wait_for_exit returns when the child exits")
    check(
        time.monotonic() - started < 2.0,
        "the exit wait returned on the EVENT, not by exhausting its cap",
    )
    child.wait()

    with tempfile.TemporaryDirectory() as raw:
        root = Path(raw)
        staged = root / "staged.me3"
        staged.write_text("profileVersion = \"v1\"\n", encoding="utf-8")

        global RUN_STATE_ROOT
        previous_root, RUN_STATE_ROOT = RUN_STATE_ROOT, root
        try:
            state = RunState(
                run_id="selftest",
                pid=999_999_999,
                profile=str(staged),
                remove_paths=[str(staged)],
            )
            state.save()
            check(state.state_file.is_file(), "run state saves atomically")

            loaded = RunState.load(state.state_file)
            check(
                loaded is not None and loaded.remove_paths == [str(staged)],
                "run state round-trips through disk",
            )

            collected = collect_dead_runs(root)
            check(
                any(run_id == "selftest" for run_id, _ in collected),
                "GC collects a run whose process is gone",
            )
            check(not staged.exists(), "GC actually removed the staged file")
            check(collect_dead_runs(root) == [], "GC is idempotent -- a second pass finds nothing")

            live = RunState(
                run_id="live", pid=os.getpid(), profile="", remove_paths=[str(root / "keep")]
            )
            (root / "keep").write_text("x", encoding="utf-8")
            live.save()
            collect_dead_runs(root)
            check((root / "keep").exists(), "GC leaves a run whose process is still alive alone")

            # The evidence must survive cleanup. A run's artifacts are redirected into its state
            # directory at launch (er-run-branch.py's ARTIFACT_ENV), so a cleanup that removed the
            # directory would destroy exactly what the redirect exists to keep -- and would do it
            # to a finished run, at the moment someone came back to read it.
            evidence = RunState(
                run_id="finished",
                pid=999_999_998,
                profile=str(root / "finished.me3"),
                remove_paths=[str(root / "finished.me3")],
            )
            (root / "finished.me3").write_text("staged", encoding="utf-8")
            evidence.save()
            (evidence.directory / "er-quickload-continue-trace.log").write_text(
                "RUN EVIDENCE\n", encoding="utf-8"
            )
            evidence.cleanup()
            check(
                not (root / "finished.me3").exists(),
                "cleanup still removes what the run STAGED",
            )
            check(
                not evidence.state_file.exists(),
                "cleanup still removes run.json, so GC does not keep rediscovering the run",
            )
            check(
                (evidence.directory / "er-quickload-continue-trace.log").read_text(
                    encoding="utf-8"
                )
                == "RUN EVIDENCE\n",
                "cleanup does NOT remove what the run WROTE -- the artifacts outlive the run",
            )
        finally:
            RUN_STATE_ROOT = previous_root

    for label, passed in proc_read_selftest():
        check(passed, label)

    print("selftest:", "PASS" if ok else "FAIL")
    return 0 if ok else 1


def proc_read_selftest() -> list[tuple[str, bool]]:
    """The /proc read helpers, on recorded text and on a child process with planted memory.

    A child is the target for the memory reads, so the cross-process path is what runs, not a
    same-process shortcut. The syscall decoding runs on recorded lines because a live thread's
    state cannot be chosen.
    """
    import subprocess
    import sys

    results: list[tuple[str, bool]] = []
    blocked = parse_thread_syscall("202 0x1 0x80 0x0 0x0 0x0 0x0 0x7ffd1000 0x7f0012345678")
    results.append(("a blocked thread's syscall line gives nr, sp and pc",
                    blocked["state"] == "blocked" and blocked["nr"] == 202
                    and blocked["sp"] == 0x7FFD1000 and blocked["pc"] == 0x7F0012345678
                    and blocked["args"] == [1, 0x80, 0, 0, 0, 0]))
    stopped = parse_thread_syscall("-1 0x7ffd2000 0x140001234")
    results.append(("a thread stopped outside a syscall still gives its sp",
                    stopped["state"] == "blocked" and stopped["sp"] == 0x7FFD2000))
    results.append(("a running thread has no sp",
                    parse_thread_syscall("running") == {"raw": "running", "state": "running",
                                                        "sp": None, "pc": None}))
    results.append(("an unparsable syscall line has no sp",
                    parse_thread_syscall("x y z")["sp"] is None
                    and parse_thread_syscall("")["state"] == "unparsed"))
    window = (0x140001000).to_bytes(8, "little") + (5).to_bytes(8, "little") + bytes(8)
    results.append(("stack_qwords leaves out the window's last qword, as the scanners always did",
                    list(stack_qwords(window)) == [(0, 0x140001000), (8, 5)]))

    me = os.getpid()
    my_comm = Path(f"/proc/{me}/comm").read_text(encoding="utf-8").strip()
    results.append(("pids_by_comm finds this process by its comm", me in pids_by_comm(my_comm)))
    results.append(("find_pid_by_name resolves this process's comm",
                    find_pid_by_name(my_comm) is not None))
    results.append(("find_pid_by_name answers None for a missing name",
                    find_pid_by_name("no-such-process-x") is None))
    regions = memory_regions(me)
    results.append(("memory_regions parses this process's maps, [stack] included",
                    any(path == "[stack]" for _s, _e, _p, path in regions)))
    results.append(("live_threads lists this process's own thread", len(live_threads(me)) >= 1))
    handle = open_process_memory(me)
    results.append(("open_process_memory opens a read-only handle", handle is not None))
    if handle is not None:
        handle.close()
    own = thread_syscall(me, me)
    results.append(("thread_syscall reads this process's main thread",
                    own["state"] in ("blocked", "running")))
    results.append(("thread_syscall reports a missing thread as gone",
                    thread_syscall(me, 999_999_999)["state"] in ("gone", "unreadable")))

    child_source = (
        "import ctypes, struct, sys\n"
        "buf = ctypes.create_string_buffer(4096)\n"
        "struct.pack_into('<Q', buf, 8, 0xfeedfacecafe)\n"
        "struct.pack_into('<Q', buf, 24, 0xfeedfacecafe)\n"
        "print(ctypes.addressof(buf), flush=True)\n"
        "sys.stdin.readline()\n"
    )
    child = subprocess.Popen(
        [sys.executable, "-c", child_source], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    )
    try:
        line = child.stdout.readline().strip() if child.stdout else ""
        if not line.isdigit():
            return results + [(f"the selftest child reported an address (got {line!r})", False)]
        base = int(line)
        data = read_bytes(child.pid, base, 32)
        results.append(("read_bytes reads a planted qword across processes",
                        data is not None and int.from_bytes(data[8:16], "little") == 0xFEEDFACECAFE))
        results.append(("read_bytes refuses an unmapped address", read_bytes(child.pid, 1 << 46, 8) is None))
        spans = [(s, e, path or "[anon]") for s, e, perms, path in memory_regions(child.pid)
                 if "r" in perms and s <= base < e]
        hits, capped = scan_qword(child.pid, 0xFEEDFACECAFE, spans, limit=64)
        found = {address for address, _label in hits}
        results.append(("scan_qword finds both planted slots",
                        {base + 8, base + 24} <= found and not capped))
        one, capped_one = scan_qword(child.pid, 0xFEEDFACECAFE, spans, limit=1)
        results.append(("scan_qword stops at its limit and says so", len(one) == 1 and capped_one))
        above, _ = scan_qword(child.pid, 0xFEEDFACECAFE, spans, limit=64, low=base + 16)
        results.append(("scan_qword skips addresses below `low`",
                        base + 8 not in {a for a, _l in above} and base + 24 in {a for a, _l in above}))
    finally:
        child.kill()
        child.wait(timeout=SELFTEST_CHILD_REAP_SECONDS)
    return results


if __name__ == "__main__":
    import sys

    sys.exit(selftest())
