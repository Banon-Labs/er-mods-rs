//! Finding Seamless's session object without detouring anything inside `ersc.dll`: MinHook's
//! five-byte patch there faults at `0x140010043` with no input (`show` ersc+0x241a0 at ~50s and
//! 29.5s on run `br-20260909-234803-535c`, the lobby-key builder ersc+0xad6e0 at 30.6s), while
//! Frida's `Interceptor` on `ersc+0x241a0` works for a whole session. This walks `ersc.dll`'s own
//! writable sections, testing each qword against a signature strong enough to identify the object.
//! It reads only.
//!
//! The signature's narrowings, each from a live failure:
//!
//! | accepted | what it really was | what it cost |
//! |---|---|---|
//! | zeroed memory | a zeroed global | `state 0x00` forever, so the filter read an invasion as permanently in flight and refused every map warp for the run |
//! | `0x61`, `0x62`, `0x63` | a UTF-16 text buffer | the "session state" tracked the text as it changed |
//! | `0x3dfadb` | a 3-byte-misaligned window into a table of Wine pointers | four rejections, zero cancellations, `owner 0x0` for the run |
//! | `0x143c0cdc0` | `eldenring.exe+0x3c0cdc0`, the game's own `.data` | ersc+0x25871 locked a static global nothing unlocks; the main thread waited until the 30s stall watchdog fired |
//! | `0x860f90f8` | an allocation with no mutex at `+0x100` | one rejection judged, not cancelled, and the invasion proceeded |
//!
//! The last is why [`super::identifies_a_session`] asks
//! [`super::lock_report::mutex_shape_identifies_a_session`] at discovery time.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::{
    addressable_session_pointer, ersc, identifies_a_session, osm_tag_matches,
    plausible_session_pointer,
};

/// A 32-bit read built from the two 16-bit reads `er-game-base` actually exposes.
#[cfg(windows)]
fn read_u32(addr: usize) -> Option<u32> {
    let low = unsafe { er_game_base::mem::safe_read_u16(addr) }? as u32;
    let high = unsafe { er_game_base::mem::safe_read_u16(addr + 2) }? as u32;
    Some(low | (high << 16))
}

/// PE constants for walking `ersc.dll`'s own section table at runtime.
const PE_LFANEW: usize = 0x3c;
const PE_NUMBER_OF_SECTIONS: usize = 6;
const PE_SIZE_OF_OPTIONAL_HEADER: usize = 20;
const PE_OPTIONAL_HEADER: usize = 24;
const SECTION_HEADER_SIZE: usize = 40;
const SECTION_VIRTUAL_SIZE: usize = 8;
const SECTION_VIRTUAL_ADDRESS: usize = 12;
const SECTION_CHARACTERISTICS: usize = 36;
const IMAGE_SCN_MEM_WRITE: u32 = 0x8000_0000;
/// Stop after this many candidate qwords, so a malformed header cannot turn this into a hang.
/// Seamless v2.0.1's writable sections total `0xafa0a5` bytes (10.98 MB, the `ERSC` section 10.94
/// MB), 1,438,740 qwords; `1 << 22` leaves room for growth (`1 << 18` silently stopped at 18.2%).
pub(super) const SESSION_SCAN_QWORD_BUDGET: usize = 1 << 22;

/// How much is read per `ReadProcessMemory` call: a page, the granularity at which mapped-or-not
/// differs. Word-by-word guarded reads were 1.44 million kernel calls per pass and put the main
/// thread at 100% of a core (2026-09-04); a page at a time is 2,812.
const SESSION_SCAN_CHUNK_BYTES: usize = 0x1000;

/// Find Seamless's session object by walking `ersc.dll`'s writable sections (its globals). The
/// pointer cannot be read off a call site (`show` and the lobby-key builder are dispatched
/// indirectly). Two shapes are accepted, as `resolve_session` does with `OSM`: the pointer is the
/// session, or the session is one hop away at `+ NEXT_OBJECT_OFFSET`.
#[cfg(windows)]
fn scan_for_session(base: usize, abi: &ersc::Abi) -> Option<(usize, usize, usize)> {
    let lfanew = unsafe { er_game_base::mem::safe_read_usize(base + PE_LFANEW) }? & 0xffff_ffff;
    let nt = base + lfanew;
    let sections = unsafe { er_game_base::mem::safe_read_u16(nt + PE_NUMBER_OF_SECTIONS) }?;
    let optional = unsafe { er_game_base::mem::safe_read_u16(nt + PE_SIZE_OF_OPTIONAL_HEADER) }?;
    let table = nt + PE_OPTIONAL_HEADER + optional as usize;
    let mut budget = SESSION_SCAN_QWORD_BUDGET;
    // One allocation for the whole scan, reused per page.
    let mut buffer = vec![0u8; SESSION_SCAN_CHUNK_BYTES];
    // `bare`: a global pointing straight at a session (no owner, so `owner: 0`).
    // `owned`: a global pointing at an object whose `+ NEXT_OBJECT_OFFSET` is a session, so that
    // object is the OSM; the only shape that lets the filter act.
    let mut bare: Option<(usize, usize)> = None;
    let mut owned: Option<(usize, usize, usize)> = None;
    for index in 0..sections as usize {
        let header = table + index * SECTION_HEADER_SIZE;
        let characteristics = read_u32(header + SECTION_CHARACTERISTICS)?;
        if characteristics & IMAGE_SCN_MEM_WRITE == 0 {
            continue;
        }
        let virtual_size = read_u32(header + SECTION_VIRTUAL_SIZE)?;
        let virtual_address = read_u32(header + SECTION_VIRTUAL_ADDRESS)?;
        let start = base + virtual_address as usize;
        let end = start + virtual_size as usize;
        let mut cursor = start;
        while cursor < end && budget > 0 {
            let span = SESSION_SCAN_CHUNK_BYTES.min(end - cursor);
            let page = &mut buffer[..span];
            // An unreadable page is skipped whole (ordinary inside a committed section).
            if !unsafe { er_game_base::mem::read_bytes(cursor, page) } {
                cursor += span;
                continue;
            }
            for (word_index, word) in page.as_chunks::<8>().0.iter().enumerate() {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let candidate = usize::from_le_bytes(*word);
                // The free half only. The `VirtualQuery` half runs inside `identifies_a_session`,
                // after the field reads have already rejected almost everything.
                if !addressable_session_pointer(candidate) {
                    continue;
                }
                let slot = cursor + word_index * 8;
                if identifies_a_session(abi, candidate, true) {
                    // Remember it and keep looking for an owner (this shape matched on this
                    // machine: session 0x1801b2560 via slot 0x18021a640).
                    if bare.is_none() {
                        bare = Some((slot, candidate));
                    }
                    continue;
                }
                if let Some(next) = unsafe {
                    er_game_base::mem::safe_read_usize(candidate + ersc::NEXT_OBJECT_OFFSET)
                } && next != 0
                    && identifies_a_session(abi, next, true)
                {
                    // `candidate` is the OSM (`*(osm + NEXT_OBJECT_OFFSET)` is the session).
                    // Agreement with a bare hit is a reason to stop early, never to reject: a
                    // wrong bare hit must not veto every real owner (2026-09-06).
                    if !plausible_session_pointer(candidate) {
                        continue;
                    }
                    if osm_tag_matches(candidate)
                        || bare.is_some_and(|(_, session)| session == next)
                    {
                        return Some((slot, next, candidate));
                    }
                    if owned.is_none() {
                        owned = Some((slot, next, candidate));
                    }
                }
            }
            cursor += span;
        }
    }
    if budget == 0 && !SCAN_BUDGET_EXHAUSTED.swap(true, Ordering::SeqCst) {
        crate::standalone_log(format_args!(
            "local-invasion: the session scan ran out of budget after \
             {SESSION_SCAN_QWORD_BUDGET} qwords, so it did NOT cross all of ersc.dll's writable \
             data. A result below is what was found in the part that was reached, and a missing \
             owner may simply be past the cut."
        ));
    }
    // An owner beats a bare session, which beats nothing.
    owned.or_else(|| bare.map(|(slot, session)| (slot, session, 0)))
}

/// Host stub (`resolve_session` is not `cfg`-gated, so the scanner needs one).
#[cfg(not(windows))]
fn scan_for_session(_base: usize, _abi: &ersc::Abi) -> Option<(usize, usize, usize)> {
    None
}

/// [`scan_for_session`]'s cached answer, validated on the game thread (three reads); the scan
/// itself runs on the sweeper thread, because a whole-region walk per tick hard-locked the main
/// thread at 100% of a core (2026-09-04).
#[cfg(windows)]
pub(super) fn cached_scan_for_session(
    base: usize,
    abi: &'static ersc::Abi,
) -> Option<(usize, usize, usize)> {
    let session = CACHED_SESSION.load(Ordering::SeqCst);
    let owner = CACHED_OWNER.load(Ordering::SeqCst);
    let cached = (session != 0 && identifies_a_session(abi, session, false))
        .then(|| (CACHED_SLOT.load(Ordering::SeqCst), session, owner));
    // A bare hit is returned meanwhile but stays provisional: the sweeper keeps looking for its
    // owner.
    if cached.is_none() || owner == 0 {
        request_sweep(base, abi);
    }
    cached
}

/// Adopt a session proved by [`super::differential_scan`] (it moved out of idle when the player
/// invaded, which is causal), overriding the shape scan, and ask the sweeper for its owner.
/// [`owner_among`] is useless over a wide set (13,221 of 13,223 idle-shaped objects had a holder,
/// run br-20260909-211819-87a5) but decisive for one proven address; without the owner every
/// cancel is declined (run br-20260910-171939-d923).
#[cfg(windows)]
pub(super) fn adopt_proven_session(session: usize) {
    CACHED_SESSION.store(session, Ordering::SeqCst);
    CACHED_OWNER.store(0, Ordering::SeqCst);
    // On the sweeper: `owner_among` walks every committed private region.
    PROVEN_SESSION_WANTING_OWNER.store(session, Ordering::SeqCst);
    SWEEP_BUDGET.store(SESSION_SCAN_MAX_SWEEPS, Ordering::SeqCst);
    raise_sweep_request();
}

/// A session proved by change whose holder has not been found yet, or 0.
///
/// Written by [`adopt_proven_session`] on the game thread, read and cleared by the sweeper.
#[cfg(windows)]
static PROVEN_SESSION_WANTING_OWNER: AtomicUsize = AtomicUsize::new(0);

/// Said-once latch for the miss above, so a pending owner costs one line rather than one a pass.
#[cfg(windows)]
static PROVEN_OWNER_MISS_SAID: AtomicBool = AtomicBool::new(false);

/// Forget the cached session (the liveness check proved it is not one) and ask for a fresh sweep
/// with a refilled budget.
///
/// The differential snapshot is not cleared: it is independent evidence ("these objects read idle
/// a moment ago") and can only be retaken while idle, so clearing it here once left the next
/// invasion with nothing to narrow (run br-20260909-194041-6558).
#[cfg(windows)]
pub(super) fn invalidate_cached_session() {
    CACHED_SESSION.store(0, Ordering::SeqCst);
    CACHED_OWNER.store(0, Ordering::SeqCst);
    CACHED_SLOT.store(0, Ordering::SeqCst);
    SWEEP_BUDGET.store(SESSION_SCAN_MAX_SWEEPS, Ordering::SeqCst);
    // After the budget: the sweeper re-reads it the moment it wakes.
    raise_sweep_request();
}

#[cfg(windows)]
pub(super) fn request_sweep_now() {
    // A fresh round of passes, for a match being judged.
    SWEEP_BUDGET.store(SESSION_SCAN_MAX_SWEEPS, Ordering::SeqCst);
    raise_sweep_request();
}

/// What ends the sweeper's wait between passes.
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pacing {
    /// A request, and nothing else. Used when the budget owes no passes, so no interval can make
    /// the next look any more likely to succeed than this one was.
    UntilRequested,
    /// A request, or [`SESSION_SCAN_SWEEP_INTERVAL`] -- whichever lands first. The interval is the
    /// pacing that keeps a worker thread off a whole core while passes are still owed.
    AtMostOnePassPerInterval,
}

/// How many sweep requests have been raised in this process: a count, so a request that arrived
/// during a scan is not lost.
#[cfg(windows)]
static SWEEP_REQUESTS: (std::sync::Mutex<u64>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

#[cfg(windows)]
fn sweep_requests_raised() -> u64 {
    *SWEEP_REQUESTS
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Publish a request and wake the sweeper if it is waiting on one.
#[cfg(windows)]
fn raise_sweep_request() {
    let (raised, wake) = &SWEEP_REQUESTS;
    {
        let mut count = raised
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *count = count.wrapping_add(1);
    }
    wake.notify_all();
}

/// Block until a request newer than `seen` is raised (a match judged, a session invalidated), and
/// update `seen`.
#[cfg(windows)]
fn await_sweep_request(seen: &mut u64, pacing: Pacing) {
    let (raised, wake) = &SWEEP_REQUESTS;
    let mut count = raised
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    while *count == *seen {
        match pacing {
            Pacing::UntilRequested => {
                count = wake
                    .wait(count)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            Pacing::AtMostOnePassPerInterval => {
                let (next, outcome) = wake
                    .wait_timeout(count, SESSION_SCAN_SWEEP_INTERVAL)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                count = next;
                if outcome.timed_out() {
                    break;
                }
            }
        }
    }
    *seen = *count;
}

#[cfg(windows)]
fn request_sweep(base: usize, abi: &'static ersc::Abi) {
    if SWEEP_REQUESTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("er-invasion-warp-session-scan".to_owned())
        .spawn(move || sweep_until_answered(base, abi));
    if spawned.is_err() {
        // Degrades to "no session" rather than a retry loop.
        SWEEP_REQUESTED.store(false, Ordering::SeqCst);
    }
}

/// Find the session by what it is doing, anywhere in the process. The pointer is usually not in
/// `ersc.dll`'s data (seven runs: six fake candidates `0x3dfadb`, `0x860f90f8`, `0x451200`,
/// `0x45e00cb0`, `0xa2760038`, `0xd2c0038`, then nothing). During a join the object identifies
/// itself by three facts from the actions' disassembly:
///
/// * `+0x150` holds an active state. The invade action opens `cmp dword [rdi+0x150], 1` / `jne` --
///   it refuses to run unless idle -- and then writes `0xe` there. So from the start of a search
///   until it settles, that field cannot read `state_idle`.
/// * `+0x100` is an `_Mtx_internal_imp_t` carrying `_Mtx_try`, the bit MSVC's `std::mutex`
///   constructor writes.
/// * `_Count` at `+0x14c` is 0 or 1, because the lock is not recursive.
///
/// Reads chunks and tests inside the buffer (no kernel call per candidate; the per-qword form froze
/// the game 3.5 s every 11 s, run br-20260908-204210-6513). Sweeper thread only, after the module
/// scan fails.
#[cfg(windows)]
fn scan_address_space_for_active_session(abi: &ersc::Abi) -> Option<usize> {
    /// `_Mtx_try`, and `_Count` at `mutex + 0x4c`.
    const MTX_TRY: u32 = 0x02;
    const MTX_RECURSIVE: u32 = 0x100;
    const MTX_COUNT: usize = 0x4c;
    const MUTEX_AT: usize = 0x100;

    let active = [
        abi.state_searching,
        abi.state_offer_received,
        abi.state_cancelling,
        // The three the cancel row is drawn for that the ABI does not name individually; read out
        // of ERSC's own hide-predicate at `ersc+0x26b40`.
        0x0f,
        0x10,
        0x12,
    ];
    let found = walk_private_memory(abi, |address, session_state| {
        if !active.contains(&session_state) {
            return false;
        }
        let Some(kind) = read_u32(address + MUTEX_AT) else {
            return false;
        };
        let Some(count) = read_u32(address + MUTEX_AT + MTX_COUNT) else {
            return false;
        };
        let recursive = (kind & MTX_RECURSIVE) != 0;
        (kind & MTX_TRY) != 0 && (recursive || count <= 1)
    });
    crate::standalone_log(format_args!(
        "local-invasion: active-session scan found {} object(s) with an active state at +{:#x} and \
         a std::mutex at +{MUTEX_AT:#x}{}. A count in the thousands is the shape scan failing, not \
         succeeding -- see `differential_scan`, which asks instead which of them MOVES when the \
         player invades.",
        found.len(),
        abi.session_state_offset,
        match found.first() {
            Some(first) => format!(", first {first:#x}"),
            None => String::new(),
        }
    ));
    // One is an identification; several is refused (driving the wrong one killed the process
    // twice).
    match found.len() {
        1 => Some(found[0]),
        _ => None,
    }
}

/// Which of `candidates` is owned, that is, held by some other object at its `+0x58`. Both driven
/// ERSC actions open `mov rdi, [rcx + 0x58]`, so the real session has a holder and a look-alike
/// generally does not (`scripts/frida/ersc-handoff.js`'s `ownerOf`). One pass over committed private
/// memory; `(session, owner)` only when exactly one session has a holder. Sweeper thread only.
#[cfg(windows)]
pub(super) fn owner_among(candidates: &[usize]) -> Option<(usize, usize)> {
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_PRIVATE: u32 = 0x2_0000;
    const MBI_SIZE: usize = 48;
    const MAX_REGIONS: usize = 1 << 16;
    const MAX_REGION_BYTES: usize = 64 << 20;
    const CHUNK: usize = 64 * 1024;

    unsafe extern "system" {
        fn VirtualQuery(
            address: *const core::ffi::c_void,
            buffer: *mut core::ffi::c_void,
            length: usize,
        ) -> usize;
    }

    if candidates.is_empty() {
        return None;
    }
    let wanted: std::collections::HashSet<usize> = candidates.iter().copied().collect();
    let mut hits: Vec<(usize, usize)> = Vec::new();
    let mut info = [0u8; MBI_SIZE];
    let mut buffer = vec![0u8; CHUNK];
    let mut address: usize = 0x1_0000;
    for _ in 0..MAX_REGIONS {
        let wrote = unsafe {
            VirtualQuery(
                address as *const core::ffi::c_void,
                info.as_mut_ptr().cast(),
                MBI_SIZE,
            )
        };
        if wrote == 0 {
            break;
        }
        let field = |at: usize, width: usize| -> usize {
            let mut value = 0usize;
            for index in 0..width {
                value |= (info[at + index] as usize) << (index * 8);
            }
            value
        };
        let base = field(0x00, 8);
        let size = field(0x18, 8);
        let state = field(0x20, 4) as u32;
        let kind = field(0x28, 4) as u32;
        if size == 0 {
            break;
        }
        if state == MEM_COMMIT && kind == MEM_PRIVATE && size <= MAX_REGION_BYTES {
            let end = base + size;
            let mut cursor = base;
            while cursor < end {
                let span = CHUNK.min(end - cursor);
                let window = &mut buffer[..span];
                if unsafe { er_game_base::mem::read_bytes(cursor, window) } {
                    let mut offset = 0usize;
                    while offset + 8 <= span {
                        let value = usize::from_le_bytes(
                            window[offset..offset + 8].try_into().expect("eight bytes"),
                        );
                        // The holder is `0x58` below, and must itself be a plausible heap object.
                        if wanted.contains(&value) {
                            let at = cursor + offset;
                            if at >= ersc::NEXT_OBJECT_OFFSET {
                                let owner = at - ersc::NEXT_OBJECT_OFFSET;
                                if unsafe { er_game_base::mem::is_heap_aligned_ptr(owner) } {
                                    hits.push((value, owner));
                                }
                            }
                        }
                        offset += 8;
                    }
                }
                cursor += span.saturating_sub(8).max(8);
            }
        }
        let Some(next) = base.checked_add(size) else {
            break;
        };
        address = next;
    }
    let sessions: std::collections::HashSet<usize> = hits.iter().map(|(s, _)| *s).collect();
    crate::standalone_log(format_args!(
        "local-invasion: owner scan over {} survivor(s) found {} holder(s) naming {} distinct \
         session(s){}",
        candidates.len(),
        hits.len(),
        sessions.len(),
        match hits.first() {
            Some((session, owner)) => format!(", first session {session:#x} owner {owner:#x}"),
            None => String::new(),
        }
    ));
    // Several holders of one session are fine; the session count must be one.
    if sessions.len() != 1 {
        return None;
    }
    hits.first().copied()
}

/// The cached form of [`owner_from_item_handler_closure`], and the only one the game thread may
/// call: a hit is remembered as the needle's address, so revalidating is the handler's own
/// three-hop read; a miss hands the walk to the needle walker thread.
#[cfg(windows)]
pub(super) fn cached_owner_from_item_handler_closure(
    base: usize,
    abi: &'static ersc::Abi,
) -> Option<(usize, usize)> {
    let at = NEEDLE_CLOSURE.load(Ordering::SeqCst);
    if at != 0 {
        // Revalidate by pointer identity, not with the state-sensitive `identifies_a_session` (that
        // cost 90 walks on run br-20260917-025609-d24a; `scripts/er-closure-chain-stability.py` at
        // bfd44e77 saw owner and session identical across 24 samples in states `0x12` and `0x16`).
        let still = unsafe { er_game_base::mem::safe_read_usize(at - 8) }
            .and_then(|captured| unsafe {
                er_game_base::mem::safe_read_usize(captured + abi.item_handler_owner_offset)
            })
            .and_then(|owner| {
                unsafe { er_game_base::mem::safe_read_usize(owner + ersc::NEXT_OBJECT_OFFSET) }
                    .map(|session| (session, owner))
            });
        let remembered = (
            NEEDLE_SESSION.load(Ordering::SeqCst),
            NEEDLE_OWNER.load(Ordering::SeqCst),
        );
        if remembered.0 != 0 && still == Some(remembered) {
            return Some(remembered);
        }
        // The object moved or died. Drop it and let the paced walk find it again.
        NEEDLE_CLOSURE.store(0, Ordering::SeqCst);
    }
    // A miss never walks on the game thread (2026-10-19: three walks froze it 0.12 s, 0.75 s and
    // 1.8 s before the title).
    request_needle_walk(base, abi);
    None
}

/// Start the needle walker unless one is already running. It repeats one pass per
/// [`NEEDLE_WALK_INTERVAL`] until a pass fills the cache, since Seamless registers its handler some
/// way into a run (run br-20260917-024652-20b0: zero matches for fifty-odd passes, then one).
#[cfg(windows)]
fn request_needle_walk(base: usize, abi: &'static ersc::Abi) {
    if NEEDLE_WALK_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("er-invasion-warp-needle-walk".to_owned())
        .spawn(move || {
            // Clock-paced: the handler registration raises no observable event. The condvar only
            // spaces the passes.
            let (lock, pace) = &NEEDLE_WALK_PACE;
            while owner_from_item_handler_closure(base, abi).is_none() {
                let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let _ = pace
                    .wait_timeout(guard, NEEDLE_WALK_INTERVAL)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            NEEDLE_WALK_RUNNING.store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        // Degrades to "no session", never to a walk on the game thread.
        NEEDLE_WALK_RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Host-side stub. The needle walk is a Windows memory walk and has no meaning off the target.
#[cfg(not(windows))]
pub(super) fn cached_owner_from_item_handler_closure(
    _base: usize,
    _abi: &ersc::Abi,
) -> Option<(usize, usize)> {
    None
}

/// Find Seamless's owner object by the one pointer only Seamless writes, returning the same
/// `(session, owner)` pair as [`scan_for_session`]. The object is on the game heap, out of that
/// scan's reach (run `br-20260917-024109-9973`). Seamless stores [`ersc::Abi::item_handler_rva`]
/// one qword after the object it captured; the handler reads the owner from it at
/// [`ersc::Abi::item_handler_owner_offset`] and the session from the owner at
/// [`ersc::NEXT_OBJECT_OFFSET`]. Several distinct sessions answer `None`. Sweeper threads only.
#[cfg(windows)]
fn owner_from_item_handler_closure(base: usize, abi: &ersc::Abi) -> Option<(usize, usize)> {
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_PRIVATE: u32 = 0x2_0000;
    const MBI_SIZE: usize = 48;
    const MAX_REGIONS: usize = 1 << 16;
    const MAX_REGION_BYTES: usize = 64 << 20;
    const CHUNK: usize = 64 * 1024;

    unsafe extern "system" {
        fn VirtualQuery(
            address: *const core::ffi::c_void,
            buffer: *mut core::ffi::c_void,
            length: usize,
        ) -> usize;
    }

    let needle = base + abi.item_handler_rva;
    // `(session, owner, closure address)`; the address is what gets cached.
    let mut hits: Vec<(usize, usize, usize)> = Vec::new();
    let mut info = [0u8; MBI_SIZE];
    let mut buffer = vec![0u8; CHUNK];
    let mut address: usize = 0x1_0000;
    for _ in 0..MAX_REGIONS {
        let wrote = unsafe {
            VirtualQuery(
                address as *const core::ffi::c_void,
                info.as_mut_ptr().cast(),
                MBI_SIZE,
            )
        };
        if wrote == 0 {
            break;
        }
        let field = |at: usize, width: usize| -> usize {
            let mut value = 0usize;
            for index in 0..width {
                value |= (info[at + index] as usize) << (index * 8);
            }
            value
        };
        let region = field(0x00, 8);
        let size = field(0x18, 8);
        let state = field(0x20, 4) as u32;
        let kind = field(0x28, 4) as u32;
        if size == 0 {
            break;
        }
        if state == MEM_COMMIT && kind == MEM_PRIVATE && size <= MAX_REGION_BYTES {
            let end = region + size;
            let mut cursor = region;
            while cursor < end {
                let span = CHUNK.min(end - cursor);
                let window = &mut buffer[..span];
                if unsafe { er_game_base::mem::read_bytes(cursor, window) } {
                    let mut offset = 0usize;
                    while offset + 8 <= span {
                        let value = usize::from_le_bytes(
                            window[offset..offset + 8].try_into().expect("eight bytes"),
                        );
                        if value == needle
                            && offset >= 8
                            && let at = cursor + offset
                            && let Some((session, owner)) = closure_resolves_to_a_session(abi, at)
                        {
                            hits.push((session, owner, at));
                        }
                        offset += 8;
                    }
                }
                cursor += span.saturating_sub(8).max(8);
            }
        }
        let Some(next) = region.checked_add(size) else {
            break;
        };
        address = next;
    }
    let sessions: std::collections::HashSet<usize> = hits.iter().map(|(s, _, _)| *s).collect();
    crate::standalone_log(format_args!(
        "local-invasion: item-handler needle {needle:#x} matched {} closure(s) naming {} distinct \
         session(s){}",
        hits.len(),
        sessions.len(),
        match hits.first() {
            Some((session, owner, _)) => format!(", first session {session:#x} owner {owner:#x}"),
            None => String::new(),
        }
    ));
    if sessions.len() != 1 {
        return None;
    }
    let (session, owner, at) = *hits.first()?;
    NEEDLE_SESSION.store(session, Ordering::SeqCst);
    NEEDLE_OWNER.store(owner, Ordering::SeqCst);
    NEEDLE_CLOSURE.store(at, Ordering::SeqCst);
    Some((session, owner))
}

/// Follow one candidate closure to the session it names, if it names one.
///
/// `at` is the address the needle was found at, so the captured object is the qword before it.
#[cfg(windows)]
fn closure_resolves_to_a_session(abi: &ersc::Abi, at: usize) -> Option<(usize, usize)> {
    let captured = unsafe { er_game_base::mem::safe_read_usize(at - 8) }?;
    if captured == 0 || !unsafe { er_game_base::mem::is_heap_aligned_ptr(captured) } {
        return None;
    }
    let owner =
        unsafe { er_game_base::mem::safe_read_usize(captured + abi.item_handler_owner_offset) }?;
    if owner == 0 || !unsafe { er_game_base::mem::is_heap_aligned_ptr(owner) } {
        return None;
    }
    let session = unsafe { er_game_base::mem::safe_read_usize(owner + ersc::NEXT_OBJECT_OFFSET) }?;
    if session == 0 || !identifies_a_session(abi, session, true) {
        return None;
    }
    Some((session, owner))
}

/// Read the session state field at `address`, or `None` if it is not readable (one dword, for the
/// differential scan's re-tests).
#[cfg(windows)]
pub(super) fn read_state_at(abi: &ersc::Abi, address: usize) -> Option<u32> {
    read_u32(address + abi.session_state_offset)
}

/// Walk the game's committed private memory and collect every 8-aligned address `keep` accepts.
/// `keep` receives the address and the dword already read from its state field.
#[cfg(windows)]
pub(super) fn walk_private_memory(
    abi: &ersc::Abi,
    mut keep: impl FnMut(usize, u32) -> bool,
) -> Vec<usize> {
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_PRIVATE: u32 = 0x2_0000;
    const MBI_SIZE: usize = 48;
    const MBI_BASE: usize = 0x00;
    const MBI_REGION_SIZE: usize = 0x18;
    const MBI_STATE: usize = 0x20;
    const MBI_TYPE: usize = 0x28;
    const MAX_REGIONS: usize = 1 << 16;
    const MAX_REGION_BYTES: usize = 64 << 20;
    const CHUNK: usize = 64 * 1024;
    const OBJECT_SPAN: usize = 0x160;

    unsafe extern "system" {
        fn VirtualQuery(
            address: *const core::ffi::c_void,
            buffer: *mut core::ffi::c_void,
            length: usize,
        ) -> usize;
    }

    let mut info = [0u8; MBI_SIZE];
    let mut buffer = vec![0u8; CHUNK];
    let mut address: usize = 0x1_0000;
    let mut found: Vec<usize> = Vec::new();
    for _ in 0..MAX_REGIONS {
        let wrote = unsafe {
            VirtualQuery(
                address as *const core::ffi::c_void,
                info.as_mut_ptr().cast(),
                MBI_SIZE,
            )
        };
        if wrote == 0 {
            break;
        }
        let field = |at: usize, width: usize| -> usize {
            let mut value = 0usize;
            for index in 0..width {
                value |= (info[at + index] as usize) << (index * 8);
            }
            value
        };
        let base = field(MBI_BASE, 8);
        let size = field(MBI_REGION_SIZE, 8);
        let state = field(MBI_STATE, 4) as u32;
        let kind = field(MBI_TYPE, 4) as u32;
        if size == 0 {
            break;
        }
        if state == MEM_COMMIT && kind == MEM_PRIVATE && size <= MAX_REGION_BYTES {
            let end = base + size;
            let mut cursor = base;
            while cursor < end {
                let span = CHUNK.min(end - cursor);
                let window = &mut buffer[..span];
                if unsafe { er_game_base::mem::read_bytes(cursor, window) } {
                    let mut offset = 0usize;
                    while offset + OBJECT_SPAN <= span {
                        let at = offset + abi.session_state_offset;
                        let session_state =
                            u32::from_le_bytes(window[at..at + 4].try_into().expect("four bytes"));
                        if keep(cursor + offset, session_state) {
                            found.push(cursor + offset);
                        }
                        offset += 8;
                    }
                }
                cursor += span.saturating_sub(OBJECT_SPAN).max(8);
            }
        }
        let Some(next) = base.checked_add(size) else {
            break;
        };
        address = next;
    }
    found
}

/// Sweep until an owner is found or the attempts run out, publishing each answer as it lands.
/// Blocks on [`await_sweep_request`] between passes (a sweep costs seconds of one core).
#[cfg(windows)]
fn sweep_until_answered(base: usize, abi: &'static ersc::Abi) {
    let mut seen = sweep_requests_raised();
    loop {
        // Spend a pass only when one is owed (`request_sweep_now` refills the budget where a match
        // is judged; spending them all at startup left none for the match, run
        // br-20260908-210312-80d7).
        if SWEEP_BUDGET.load(Ordering::SeqCst) == 0 {
            await_sweep_request(&mut seen, Pacing::UntilRequested);
            continue;
        }
        // Before the pass, so a request arriving during it ends the next wait at once.
        seen = sweep_requests_raised();
        SWEEP_BUDGET.fetch_sub(1, Ordering::SeqCst);
        // A change-proven session first: `owner_among` over one address is unambiguous.
        let proven = PROVEN_SESSION_WANTING_OWNER.load(Ordering::SeqCst);
        if proven != 0 {
            match owner_among(&[proven]) {
                Some((session, owner)) => {
                    crate::standalone_log(format_args!(
                        "local-invasion: owner {owner:#x} found for the change-proven session \
                         {session:#x} -- it is the object holding it at +{:#x}, which is the \
                         `this` ERSC's own actions take. Cancel can be driven now.",
                        ersc::NEXT_OBJECT_OFFSET
                    ));
                    CACHED_SLOT.store(0, Ordering::SeqCst);
                    CACHED_OWNER.store(owner, Ordering::SeqCst);
                    CACHED_SESSION.store(session, Ordering::SeqCst);
                    PROVEN_SESSION_WANTING_OWNER.store(0, Ordering::SeqCst);
                    SWEEP_BUDGET.store(0, Ordering::SeqCst);
                    return;
                }
                // Stays pending; the budget bounds the passes.
                None => {
                    if !PROVEN_OWNER_MISS_SAID.swap(true, Ordering::SeqCst) {
                        crate::standalone_log(format_args!(
                            "local-invasion: no object in committed private memory holds the \
                             change-proven session {proven:#x} at +{:#x}. Retrying while passes \
                             are owed; until one is found the filter judges but cannot cancel.",
                            ersc::NEXT_OBJECT_OFFSET
                        ));
                    }
                }
            }
        }
        // Record what reads idle now, before the player invades: the real session moves out of
        // idle then and an impostor does not.
        let (held, rounds) = super::differential_scan::progress();
        if rounds == 0 {
            let recorded = super::differential_scan::snapshot_idle_candidates(abi);
            if recorded != held {
                crate::standalone_log(format_args!(
                    "local-invasion: differential scan armed -- {recorded} object(s) currently read \
                     idle with a session-shaped mutex. Invade once and everything that did not move \
                     is eliminated."
                ));
            }
        }
        // Ownership is the identification, so it is asked of whatever is recorded, before any join.
        let recorded_now = super::differential_scan::survivors();
        if recorded_now.len() > OWNER_SCAN_MAX_CANDIDATES {
            if !OWNER_SCAN_TOO_WIDE_SAID.swap(true, Ordering::SeqCst) {
                crate::standalone_log(format_args!(
                    "local-invasion: owner scan declined -- {} candidates is past the                      {OWNER_SCAN_MAX_CANDIDATES} it can answer at. Being pointed at is common:                      measured on run br-20260909-211819-87a5, 13,221 of 13,223 idle-shaped objects                      had a holder, so the test says nothing until a join has narrowed the set.",
                    recorded_now.len()
                ));
            }
        } else if !recorded_now.is_empty()
            && let Some((session, owner)) = owner_among(&recorded_now)
        {
            crate::standalone_log(format_args!(
                "local-invasion: session {session:#x} identified by OWNERSHIP -- it is the one                  differential survivor that another object holds at +{:#x}, and its holder                  {owner:#x} is the `this` ERSC's own actions are called with. Adopting both.",
                ersc::NEXT_OBJECT_OFFSET
            ));
            CACHED_SLOT.store(0, Ordering::SeqCst);
            CACHED_OWNER.store(owner, Ordering::SeqCst);
            CACHED_SESSION.store(session, Ordering::SeqCst);
            SWEEP_BUDGET.store(0, Ordering::SeqCst);
            return;
        }
        // The cheap search first (a pointer in Seamless's own data); usually it finds nothing
        // (seven runs), and the address-space scan follows.
        let module_scan = scan_for_session(base, abi);
        let by_behaviour = if module_scan.is_none() {
            scan_address_space_for_active_session(abi).map(|session| (0, session, 0))
        } else {
            None
        };
        if let Some((slot, session, owner)) = module_scan.or(by_behaviour) {
            CACHED_SLOT.store(slot, Ordering::SeqCst);
            CACHED_OWNER.store(owner, Ordering::SeqCst);
            // Published last: the game thread validates this field, so it must never pair with
            // another sweep's slot or owner.
            CACHED_SESSION.store(session, Ordering::SeqCst);
            if owner != 0 {
                return;
            }
            // A bare hit: ask for its holder now (cheap for one address); an owner of 0 drives
            // nothing (run br-20260916-101429-e595: every drive declined).
            if let Some((held_session, held_owner)) = owner_among(&[session]) {
                crate::standalone_log(format_args!(
                    "local-invasion: owner {held_owner:#x} found for the bare session                      {held_session:#x} on the same pass that found it -- the drive needs a holder                      to pass as `this`, and waiting for a differential pass left runs unable to                      search at all."
                ));
                CACHED_SLOT.store(0, Ordering::SeqCst);
                CACHED_OWNER.store(held_owner, Ordering::SeqCst);
                CACHED_SESSION.store(held_session, Ordering::SeqCst);
                SWEEP_BUDGET.store(0, Ordering::SeqCst);
                return;
            }
            // A bare session is provisional, so the sweeper stays alive for the owner scan (run
            // br-20260909-202153-5a46: a join narrowed 12,493 candidates to 8 after the thread had
            // already exited).
            await_sweep_request(&mut seen, Pacing::AtMostOnePassPerInterval);
            continue;
        }
        await_sweep_request(&mut seen, Pacing::AtMostOnePassPerInterval);
    }
    #[allow(unreachable_code)]
    if !SCAN_SWEEPS_SPENT_SAID.swap(true, Ordering::SeqCst) {
        crate::standalone_log(format_args!(
            "local-invasion: the session scan has run its {SESSION_SCAN_MAX_SWEEPS} sweeps and \
             stops here. It was looking for the OSM -- an object whose +0x58 is the session -- and \
             no run has yet found one anywhere in ersc.dll's writable data, so cancel and invade \
             stay declined (er-effects-rs-9i0g). Whatever session is cached now is final for this \
             process."
        ));
    }
}

/// Host half: there is no ersc image to scan, so there is nothing to cache either.
#[cfg(not(windows))]
pub(super) fn cached_scan_for_session(
    base: usize,
    abi: &ersc::Abi,
) -> Option<(usize, usize, usize)> {
    scan_for_session(base, abi)
}

/// How narrow the candidate set has to be before the owner scan is worth running: at boot 13,223
/// idle-shaped objects had 2,100,436 holders naming 13,221 of them (run br-20260909-211819-87a5),
/// while a join leaves 8 to 27.
#[cfg(windows)]
const OWNER_SCAN_MAX_CANDIDATES: usize = 64;

/// One line when the set is too wide, not one per pass.
#[cfg(windows)]
static OWNER_SCAN_TOO_WIDE_SAID: AtomicBool = AtomicBool::new(false);

/// The closure address the item-handler needle was found at; validated thereafter, never re-walked
/// (uncached, 237 full passes on run br-20260917-024652-20b0 ran the game at about 1fps).
#[cfg(windows)]
static NEEDLE_CLOSURE: AtomicUsize = AtomicUsize::new(0);
/// The pair the cached closure resolved to, so revalidation is a pointer comparison.
#[cfg(windows)]
static NEEDLE_SESSION: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static NEEDLE_OWNER: AtomicUsize = AtomicUsize::new(0);
/// Whether a needle walker thread is alive, so a miss on every tick starts at most one.
#[cfg(windows)]
static NEEDLE_WALK_RUNNING: AtomicBool = AtomicBool::new(false);
/// Pause between needle passes while Seamless has not registered its handler yet.
#[cfg(windows)]
const NEEDLE_WALK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
/// What the needle walker waits on between passes. Never notified; see [`request_needle_walk`].
#[cfg(windows)]
static NEEDLE_WALK_PACE: (std::sync::Mutex<()>, std::sync::Condvar) =
    (std::sync::Mutex::new(()), std::sync::Condvar::new());

#[cfg(windows)]
static CACHED_SLOT: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static CACHED_SESSION: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static CACHED_OWNER: AtomicUsize = AtomicUsize::new(0);
/// Said once, not once per scan: a truncated scan repeats for as long as the session is missing.
static SCAN_BUDGET_EXHAUSTED: AtomicBool = AtomicBool::new(false);
/// How many full sweeps one budget allows: a cap, since the answer does not improve on the
/// twentieth look. Not `cfg`-gated, so the host guard can read it.
pub(super) const SESSION_SCAN_MAX_SWEEPS: usize = 8;
/// Said once, when the cap is reached.
#[cfg(windows)]
static SCAN_SWEEPS_SPENT_SAID: AtomicBool = AtomicBool::new(false);
/// Whether the sweeper thread has been started.
#[cfg(windows)]
static SWEEP_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Passes still owed. Refilled on demand rather than spent on a timer at startup.
#[cfg(windows)]
static SWEEP_BUDGET: AtomicUsize = AtomicUsize::new(SESSION_SCAN_MAX_SWEEPS);
/// The longest the sweeper waits between passes while it still owes some ([`await_sweep_request`]
/// ends at once on a request); eight span a couple of minutes of play.
#[cfg(windows)]
const SESSION_SCAN_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
