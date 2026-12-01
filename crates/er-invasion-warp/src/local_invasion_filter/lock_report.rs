//! Naming the thread that already holds ERSC's session lock, and refusing to drive an action whose
//! lock would not succeed.
//!
//! Every ERSC option action opens by locking a `std::mutex` inside the session; on 2026-09-07 the
//! first rejected match aborted there (`_Mtx_lock` nonzero, `std::system_error` errno 36). ERSC
//! holds it across zero calls at all fifteen of its own acquisition sites.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use super::{SeamlessSession, ersc, osm_tag_matches, plausible_session_pointer, state_name};

/// A handler of ours that ERSC or the game can enter, with the thread it was last entered on and
/// how many of its frames are live, so the log can turn the lock owner's thread id into a place.
struct HandlerThread {
    what: &'static str,
    /// The thread most recently seen entering this handler. Never cleared.
    last: AtomicU32,
    /// Live frames of this handler across every thread.
    depth: AtomicU32,
}

/// Every handler of ours that can be on a stack when an ERSC action is driven, addressed by the
/// index constants below.
static HANDLER_THREADS: [HandlerThread; 5] = [
    HandlerThread {
        what: "ersc show",
        last: AtomicU32::new(0),
        depth: AtomicU32::new(0),
    },
    HandlerThread {
        what: "ersc BuildLobbyKey",
        last: AtomicU32::new(0),
        depth: AtomicU32::new(0),
    },
    HandlerThread {
        what: "SetMultiplayJoinData",
        last: AtomicU32::new(0),
        depth: AtomicU32::new(0),
    },
    HandlerThread {
        what: "game task tick",
        last: AtomicU32::new(0),
        depth: AtomicU32::new(0),
    },
    HandlerThread {
        what: "ersc invade action",
        last: AtomicU32::new(0),
        depth: AtomicU32::new(0),
    },
];

pub(super) const HANDLER_ERSC_SHOW: usize = 0;
pub(super) const HANDLER_ERSC_LOBBY_KEY: usize = 1;
pub(super) const HANDLER_JOIN_DATA: usize = 2;
pub(super) const HANDLER_GAME_TASK: usize = 3;
pub(super) const HANDLER_ERSC_INVADE: usize = 4;

/// Decrements the depth its [`enter_handler`] raised, on every way out of the handler.
pub(super) struct HandlerScope(usize);

impl Drop for HandlerScope {
    fn drop(&mut self) {
        if let Some(entry) = HANDLER_THREADS.get(self.0) {
            entry.depth.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Stamp this thread onto a handler for as long as the returned scope lives (cheap enough for the
/// per-frame game task).
#[must_use]
pub(super) fn enter_handler(handler: usize) -> HandlerScope {
    if let Some(entry) = HANDLER_THREADS.get(handler) {
        entry.last.store(current_thread_id(), Ordering::SeqCst);
        entry.depth.fetch_add(1, Ordering::SeqCst);
    }
    HandlerScope(handler)
}

// Depth of ERSC callbacks this thread is inside; [`ersc_action`] refuses while it is non-zero, so
// nothing re-enters `ersc.dll` from a frame ERSC entered. A counter because `request_lobby_list`
// drives the string-filter slot, which lands in our own filter handler; thread-local because
// ERSC's Steam handlers and the game's frame task run on different threads.
//
// [`ersc_action`]: super::ersc_action
thread_local! {
    static ERSC_CALLBACK_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Lowers the depth [`enter_ersc_callback`] raised, on every way out of the handler.
pub(crate) struct ErscCallbackScope;

impl Drop for ErscCallbackScope {
    fn drop(&mut self) {
        ERSC_CALLBACK_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Mark this thread as executing inside a callback ERSC made, for as long as the scope lives.
#[must_use]
pub(crate) fn enter_ersc_callback() -> ErscCallbackScope {
    ERSC_CALLBACK_DEPTH.with(|depth| depth.set(depth.get().saturating_add(1)));
    ErscCallbackScope
}

/// Whether a frame ERSC entered is live on this thread right now.
pub(crate) fn inside_ersc_callback() -> bool {
    ERSC_CALLBACK_DEPTH.with(|depth| depth.get()) > 0
}

/// Which of our handlers a thread id belongs to, or that it belongs to none of them.
fn handler_for_thread(id: u32) -> &'static str {
    if id == 0 {
        return "no thread";
    }
    if id == MTX_THREAD_ID_UNOWNED {
        return "unowned";
    }
    for entry in &HANDLER_THREADS {
        if entry.last.load(Ordering::SeqCst) == id {
            return entry.what;
        }
    }
    "a thread none of our handlers has run on"
}

/// The handlers of ours that have a live frame right now, rendered for the log.
struct HandlersInFlight;

impl std::fmt::Display for HandlersInFlight {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut written = 0;
        for entry in &HANDLER_THREADS {
            let depth = entry.depth.load(Ordering::SeqCst);
            if depth == 0 {
                continue;
            }
            if written > 0 {
                formatter.write_str(", ")?;
            }
            write!(formatter, "{} x{depth}", entry.what)?;
            written += 1;
        }
        if written == 0 {
            formatter.write_str("none")?;
        }
        Ok(())
    }
}

/// The calling thread's id: the value `mtx_do_lock` compares `_Thread_id` against.
#[cfg(windows)]
fn current_thread_id() -> u32 {
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    unsafe { GetCurrentThreadId() }
}

/// Host builds have no thread to name; Windows never issues id zero.
#[cfg(not(windows))]
fn current_thread_id() -> u32 {
    0
}

// The `_Mtx_internal_imp_t` field offsets, read out of ersc v2.0.1's own copy of `_Mtx_unlock` at
// `ersc+0xf9830`: it decrements `+0x4c`, and when that reaches zero writes `-1` into `+0x48` and
// releases the `SRWLOCK` at `+0x10`. The base is `session+0x100` (where `ersc+0x258d0` points
// `rcx` before its lock call), derived from the guard offset (`guard = mutex+0x4c`).
const MTX_TYPE_OFFSET: usize = 0x00;
const MTX_THREAD_ID_OFFSET: usize = 0x48;
const MTX_COUNT_OFFSET: usize = 0x4c;

/// `_Mtx_recursive`. `mtx_do_lock` clears this bit before its fast-path comparison, and a mutex
/// carrying it returns success from a re-lock on the owning thread instead of `_Thrd_busy`.
const MTX_RECURSIVE: u32 = 0x100;
/// `_Mtx_plain`. A `_Type` that reduces to exactly this takes `mtx_do_lock`'s fast path, which
/// ends in `inc _Count; return _Thrd_success` and can never report the lock busy.
const MTX_PLAIN: u32 = 0x01;
/// `_Mtx_try`, the bit MSVC's `std::mutex` constructor adds. It is what puts the object on the
/// slow path, and the slow path holds the only `_Thrd_busy` return in the function.
const MTX_TRY: u32 = 0x02;
/// What `_Mtx_unlock` writes into `_Thread_id` when the last recursion level is released.
const MTX_THREAD_ID_UNOWNED: u32 = 0xffff_ffff;

/// Where the `CRITICAL_SECTION` starts inside an `_Mtx_internal_imp_t` (`int _Type` at `+0`,
/// `CRITICAL_SECTION` at `+8`, `long _Thread_id` at `+0x48`, `int _Count` at `+0x4c`), and its
/// three live fields. The section is the lock a caller blocks on.
const MTX_CRITICAL_SECTION_OFFSET: usize = 0x08;
const CS_LOCK_COUNT_OFFSET: usize = MTX_CRITICAL_SECTION_OFFSET + 0x08;
const CS_RECURSION_COUNT_OFFSET: usize = MTX_CRITICAL_SECTION_OFFSET + 0x0c;
const CS_OWNING_THREAD_OFFSET: usize = MTX_CRITICAL_SECTION_OFFSET + 0x10;

/// The largest value a Wine thread id can plausibly take in `OwningThread` (the game task tick
/// reported `0x178` on run br-20260916-040126-e719); it only separates an id from a pointer.
const CS_OWNING_THREAD_MAX: usize = 0x10_0000;

/// Whether the lock at `mutex` is one `InitializeCriticalSection` could have produced: "is the lock
/// I am about to take a lock", not "does this resemble a session".
///
/// Run br-20260916-040126-e719: the object `ersc.dll` itself points at read `_Type=0xc20693b2`,
/// `_Thread_id=0xffffffff`, `_Count=-1` (passing every bit predicate) over a `CRITICAL_SECTION` of
/// `DebugInfo=0x7f7fffee7f7fffee`, `OwningThread=0xff7fffeeff7fffee`: the `±FLT_MAX` pair an
/// axis-aligned bounding box is initialised to. Uninitialised heap cannot fake three fields:
///
/// | field | free | held | the AABB buffer |
/// |---|---|---|---|
/// | `LockCount` | `-1` | `>= 0` | `-1039889336` |
/// | `RecursionCount` | `0` | `>= 1` | `-1039933411` |
/// | `OwningThread` | `0` | a thread id | `0xff7fffeeff7fffee` |
///
/// `RecursionCount` and `OwningThread` must also agree (recursion with no owner is torn).
fn critical_section_refusal(mutex: usize) -> Option<&'static str> {
    let lock_count = unsafe { er_game_base::mem::safe_read_i32(mutex + CS_LOCK_COUNT_OFFSET) };
    let recursion = unsafe { er_game_base::mem::safe_read_i32(mutex + CS_RECURSION_COUNT_OFFSET) };
    let owner = unsafe { er_game_base::mem::safe_read_usize(mutex + CS_OWNING_THREAD_OFFSET) };
    let (Some(lock_count), Some(recursion), Some(owner)) = (lock_count, recursion, owner) else {
        return Some(
            "the `CRITICAL_SECTION` inside the session mutex did not read back, so there is no \
             lock at this address to take",
        );
    };
    critical_section_verdict(lock_count, recursion, owner)
}

/// The judgement [`critical_section_refusal`] makes, with the reads already done (testable).
fn critical_section_verdict(lock_count: i32, recursion: i32, owner: usize) -> Option<&'static str> {
    if lock_count < -1 {
        return Some(
            "`LockCount` inside the session mutex is below -1, which `InitializeCriticalSection` \
             never writes -- this is uninitialised memory, and taking it parks the caller forever",
        );
    }
    if recursion < 0 {
        return Some(
            "`RecursionCount` inside the session mutex is negative, so the lock was never \
             initialised and the first acquire would not return",
        );
    }
    if owner > CS_OWNING_THREAD_MAX {
        return Some(
            "`OwningThread` inside the session mutex is far too large to be a thread id, so this \
             is not a `CRITICAL_SECTION` -- run br-20260916-040126-e719 read 0xff7fffeeff7fffee \
             there, the `-FLT_MAX` an axis-aligned bounding box is initialised to",
        );
    }
    if (recursion == 0) != (owner == 0) {
        return Some(
            "`RecursionCount` and `OwningThread` inside the session mutex disagree about whether \
             anybody holds it, so the lock is torn and acquiring it has no defined outcome",
        );
    }
    None
}

/// Whether the lock at `mutex` is intact, for callers that want a yes or no rather than a reason.
fn critical_section_is_initialised(mutex: usize) -> bool {
    critical_section_refusal(mutex).is_none()
}

/// The session states ERSC's own hide-predicate lets its Cancel row through.
///
/// Read out of `ersc+0x26b40` (nine instructions): it loads `[this+0x58]` then `[session+0x150]`
/// and returns `state >= 0x13 || bt 0x23fff, state`, hiding `0x13` and up plus `0x00..=0x0d` and
/// `0x11`. These four are left.
const CANCEL_ROW_VISIBLE_STATES: [u32; 4] = [0x0e, 0x0f, 0x10, 0x12];

/// Renders a fault-tolerant read as hex, or says plainly that the read did not land.
struct Reading<T>(Option<T>);

impl<T: std::fmt::LowerHex> std::fmt::Display for Reading<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(value) => write!(formatter, "{value:#x}"),
            None => formatter.write_str("unreadable"),
        }
    }
}

/// What the mutex header says about who holds the lock. Shape is judged before ownership: on an
/// object that is not a mutex, `_Thread_id` is a coincidence.
fn lock_verdict(
    kind: Option<u32>,
    thread: Option<u32>,
    count: Option<u32>,
    me: u32,
) -> &'static str {
    let (Some(kind), Some(thread), Some(count)) = (kind, thread, count) else {
        return "the mutex header did not read back, so the address this session resolved to is \
                not addressable and no field above is a reading";
    };
    let reduced = kind & !MTX_RECURSIVE;
    if reduced == MTX_PLAIN {
        return "_Type reduces to _Mtx_plain, whose path through mtx_do_lock ends in \
                `inc _Count; return _Thrd_success`, so this object cannot be the one that reported \
                the lock busy";
    }
    if (reduced & MTX_TRY) == 0 {
        return "_Type is not a shape MSVC's mutex constructors write, so this object is not a \
                _Mtx_internal_imp_t at all and the session pointer is wrong";
    }
    if (kind & MTX_RECURSIVE) != 0 {
        return "the mutex is recursive, so a re-lock on the owning thread returns success and the \
                abort has to have come from somewhere other than this lock";
    }
    if thread == me {
        return if count == 0 {
            "_Thread_id is this thread while _Count is zero, which is the half-released state \
             _Mtx_unlock passes through; the reading is torn rather than settled"
        } else {
            "this thread already holds the lock, so the abort is a self-deadlock and the frame \
             that took it is on our own stack"
        };
    }
    if thread == MTX_THREAD_ID_UNOWNED || count == 0 {
        return "the lock is free at this instant, so driving the action from this thread should \
                acquire it rather than fail";
    }
    "another thread holds the lock, and mtx_do_lock blocks on that rather than reporting it busy, \
     so an abort after this reading would mean the owner changed between the read and the call"
}

/// Refuse to drive an ERSC action whose own `_Mtx_lock` would not succeed: an unreadable header, a
/// `_Type` MSVC's constructors never write, or a lock already held (the abort if ours, a blocked
/// thread if foreign). `_Mtx_plain` and recursive shapes pass, since `mtx_do_lock` cannot report
/// either busy. [`report_lock_preconditions`] logs the same fields without deciding.
pub(super) fn lock_shape_refusal(session: &SeamlessSession) -> Option<&'static str> {
    let mutex = session.session + session.abi.session_guard_offset - MTX_COUNT_OFFSET;
    let kind =
        unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_TYPE_OFFSET) }.map(|raw| raw as u32);
    let thread = unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_THREAD_ID_OFFSET) }
        .map(|raw| raw as u32);
    let count =
        unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_COUNT_OFFSET) }.map(|raw| raw as u32);
    let (Some(kind), Some(thread), Some(count)) = (kind, thread, count) else {
        return Some(
            "the mutex header at session+0x100 did not read back, so this address is not a live              session and the action's own first load would fault",
        );
    };
    // Asked before `_Type`: this is what the caller blocks on, and three agreeing fields are far
    // harder for random memory to reproduce than one four-byte word.
    if let Some(refusal) = critical_section_refusal(mutex) {
        return Some(refusal);
    }
    if !mutex_type_is_constructible(kind) {
        return Some(
            "_Type at session+0x100 is not a shape MSVC's mutex constructors write, so this is not              a _Mtx_internal_imp_t and the session pointer identifies something else",
        );
    }
    // `_Thread_id` zero means no thread has ever held this lock (`_Mtx_unlock` writes
    // [`MTX_THREAD_ID_UNOWNED`] on release; zero is the constructor's), and Seamless's own session
    // lock cannot be untouched. Measured 2026-09-15:
    //
    // | run                      | `_Type`    | `_Thread_id` | calling the invade action |
    // |--------------------------|------------|--------------|---------------------------|
    // | br-20260916-030928-9e37  | `0x100c7`  | `0x4`        | returned, state `0x1`->`0xe` |
    // | br-20260916-025336-64fc  | `0x100003` | `0x0`        | never returned            |
    //
    // The second wedged this module's worker thread and a plain Frida thread alike, so it is the
    // object, not thread context. Both carry `_Mtx_try`; only the owner field separates them.
    if thread == 0 {
        return Some(
            "`_Thread_id` at session+0x148 is zero, so no thread has ever held this lock.              `_Mtx_unlock` writes 0xffffffff on release, never zero, and Seamless has been using              its session all run -- so this object is not that session. Calling the action here is              what hung a worker thread and a Frida thread alike, both unrecoverably.",
        );
    }
    // Ownership before recursiveness: recursion makes a re-lock safe only for the owning thread,
    // and a foreign thread blocks either way. Run `br-20260916-010723-f65a` hung on
    // `about to drive ERSC invade ... state=0x1 IDLE` while the player's goods use held this mutex
    // (same signature as `br-20260909-234803-535c` in `lynchpin_use`).
    let unowned = count == 0 || thread == MTX_THREAD_ID_UNOWNED;
    if !unowned && thread != current_thread_id() {
        return Some(
            "another thread holds the session mutex, so the action would block the caller inside \
             ersc.dll rather than return",
        );
    }
    let recursive = (kind & MTX_RECURSIVE) != 0;
    if unowned || recursive || (kind & !MTX_RECURSIVE) == MTX_PLAIN {
        return None;
    }
    Some(
        "this thread already holds the session mutex, so the action's _Mtx_lock would return \
         _Thrd_busy and ERSC would throw errno 36 out of a nounwind boundary",
    )
}

/// Whether a `_Type` word is one MSVC's mutex constructors could have written: `_Mtx_plain`,
/// anything carrying `_Mtx_recursive`, or anything carrying `_Mtx_try`.
fn mutex_type_is_constructible(kind: u32) -> bool {
    let reduced = kind & !MTX_RECURSIVE;
    reduced == MTX_PLAIN || (kind & MTX_RECURSIVE) != 0 || (reduced & MTX_TRY) != 0
}

/// Whether `session` carries an `_Mtx_internal_imp_t` where a session carries one.
///
/// The identity half of [`lock_shape_refusal`] without the liveness half, as a scan signature (a
/// held lock is no reason to reject the pointer). Run br-20260908-193258-27ba latched `0x860f90f8`
/// and only the drive refused it, too late for `cached_scan_for_session`.
pub(super) fn mutex_shape_identifies_a_session(abi: &ersc::Abi, session: usize) -> bool {
    let mutex = session + abi.session_guard_offset - MTX_COUNT_OFFSET;
    let Some(kind) =
        unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_TYPE_OFFSET) }.map(|raw| raw as u32)
    else {
        return false;
    };
    // Stricter than `lock_shape_refusal`: `_Mtx_plain` is `1`, the most common non-zero dword.
    // Run br-20260908-200726-15d4 accepted `0x451200`, a stride-`0x50` table of
    // `01 00 00 00 00 00 00 00`, so the state (`+0x150`) and mutex (`+0x100`) checks read the same
    // `1`. ERSC's lock is a `std::mutex` (`_Verify_ownership_levels` inlined, see
    // `ersc::Abi::session_guard_offset`), so a real session reads `0x03`, or `0x103` recursive.
    if (kind & MTX_TRY) == 0 {
        return false;
    }
    // `_Count` on a non-recursive `std::mutex` only goes `0 -> 1` (the same `0x451200` read
    // `0x6fff`). `_Thread_id` zero means never held, the same test [`lock_shape_refusal`] makes;
    // run br-20260916-035835-073d latched `0xd780038`, which the drive refused while the scan kept
    // it, so the signature asks too.
    let thread = unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_THREAD_ID_OFFSET) };
    if thread.is_none_or(|raw| raw == 0) {
        return false;
    }
    if !critical_section_is_initialised(mutex) {
        return false;
    }
    let count = unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_COUNT_OFFSET) };
    let recursive = (kind & MTX_RECURSIVE) != 0;
    count.is_some_and(|raw| recursive || (raw as u32) <= 1)
}

/// Whether ERSC's own hide-predicate would draw its Cancel row in this state.
pub(super) fn cancel_row_offered(state: u32) -> bool {
    CANCEL_ROW_VISIBLE_STATES.contains(&state)
}

/// Refuse the Cancel action in a state where ERSC's own hide-predicate
/// ([`CANCEL_ROW_VISIBLE_STATES`]) withdraws its Cancel row, or where the state is unreadable. The
/// runtime-observed sequence runs `0x0e, 0x0f, 0x12, 0x13, 0x14, 0x15`; the row goes at `0x13`.
pub(super) fn cancel_row_refusal(session: &SeamlessSession) -> Option<String> {
    let state = unsafe {
        er_game_base::mem::safe_read_i32(session.session + session.abi.session_state_offset)
    }
    .map(|raw| raw as u32);
    let Some(state) = state else {
        return Some(
            "the session state did not read back, so whether ERSC would offer its own Cancel row              is unknown"
            .to_owned(),
        );
    };
    if cancel_row_offered(state) {
        return None;
    }
    Some(format!(
        "the session is in state {state:#x}, and ERSC's own hide-predicate draws its Cancel row          only for {CANCEL_ROW_VISIBLE_STATES:#x?} -- so this would drive a row the player could          not have clicked"
    ))
}

/// The last reading [`report_lock_preconditions`] published, hashed, so an unchanged per-frame
/// drive publishes once (run `br-20260908-185557-aa9c`: 22737 `about to drive` lines from five
/// invasions). `0` is unreachable (`reading_key` sets bit 0), so it is the empty state.
///
/// What the line reads: the first rejected match aborted inside `ersc+0x258d0`, which on v2.0.1
/// opens:
///
/// ```text
///   mov  rdi,[rcx+0x58]                 ; the session
///   lea  rsi,[rdi+0x100]                ; its std::mutex
///   call ersc+0xf9828                   ; _Mtx_lock
///   test eax,eax
///   jne  ersc+0x25915                   ; -> _Throw_Cpp_error(5), errno 36
///   cmp  dword [rdi+0x14c],0x7fffffff   ; the guard, which is also the mutex's own _Count
/// ```
///
/// `ersc+0xf9828` is `_Mtx_lock` (`xor edx,edx; jmp mtx_do_lock`), whose only nonzero return is
/// the caller's own thread id already in `_Thread_id`, `_Count` above 1, and no `MTX_RECURSIVE`.
/// So either a frame on our own stack holds the lock, or the pointer is wrong and `session+0x148`
/// happens to hold this thread's id, which `_Type` settles (`0x03` or `0x103` on a live mutex).
static LAST_REPORTED: AtomicU64 = AtomicU64::new(0);

/// Fold one reading into the latch key (FNV-1a).
fn reading_key(parts: &[u64]) -> u64 {
    let mut hash = er_game_base::fnv1a::FNV1A64_OFFSET_BASIS;
    for part in parts {
        hash = er_game_base::fnv1a::fnv1a64_extend(hash, &part.to_le_bytes());
    }
    hash | 1
}

/// Log everything the `_Mtx_lock` abort turns on, immediately before an ERSC action is driven.
/// Decides nothing.
pub(super) fn report_lock_preconditions(session: &SeamlessSession, owner: usize, what: &str) {
    let abi = session.abi;
    let mutex = session.session + abi.session_guard_offset - MTX_COUNT_OFFSET;
    let linked = unsafe { er_game_base::mem::safe_read_usize(owner + ersc::NEXT_OBJECT_OFFSET) };
    let state =
        unsafe { er_game_base::mem::safe_read_i32(session.session + abi.session_state_offset) }
            .map(|raw| raw as u32);
    let guard =
        unsafe { er_game_base::mem::safe_read_i32(session.session + abi.session_guard_offset) }
            .map(|raw| raw as u32);
    let kind =
        unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_TYPE_OFFSET) }.map(|raw| raw as u32);
    let thread = unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_THREAD_ID_OFFSET) }
        .map(|raw| raw as u32);
    let count =
        unsafe { er_game_base::mem::safe_read_i32(mutex + MTX_COUNT_OFFSET) }.map(|raw| raw as u32);
    let me = current_thread_id();
    let key = reading_key(&[
        owner as u64,
        session.session as u64,
        linked.unwrap_or(0) as u64,
        u64::from(state.unwrap_or(u32::MAX)),
        u64::from(guard.unwrap_or(u32::MAX)),
        u64::from(kind.unwrap_or(u32::MAX)),
        u64::from(thread.unwrap_or(u32::MAX)),
        u64::from(count.unwrap_or(u32::MAX)),
        what.len() as u64,
    ]);
    if LAST_REPORTED.swap(key, Ordering::SeqCst) == key {
        return;
    }
    crate::standalone_log(format_args!(
        "local-invasion: about to drive ERSC {what} -- owner=0x{owner:x} ({}, tag {}) \
         session=0x{:x} ({}) owner+0x{:x}={} ({}) state={} {} (ERSC would draw its own Cancel row: \
         {}) guard=+0x{:x}={} ({}) mutex=0x{mutex:x} _Type={} _Thread_id={} (owned by: {}) \
         _Count={} this_thread=0x{me:x} (which is: {}) in_flight=[{}]. {}",
        if plausible_session_pointer(owner) {
            "plausible"
        } else {
            "implausible"
        },
        if osm_tag_matches(owner) {
            "present"
        } else {
            "absent"
        },
        session.session,
        if plausible_session_pointer(session.session) {
            "plausible"
        } else {
            "implausible"
        },
        ersc::NEXT_OBJECT_OFFSET,
        Reading(linked),
        match linked {
            Some(next) if next == session.session => "agrees",
            Some(_) => "disagrees, so the action will lock a different object than the one read",
            None => "unreadable, so the action's own first load would fault",
        },
        Reading(state),
        state.map_or("(no name)", |raw| state_name(abi, raw)),
        match state {
            Some(raw) if CANCEL_ROW_VISIBLE_STATES.contains(&raw) => "yes",
            Some(_) => "no, so this drives a row the user could not have clicked",
            None => "unknown",
        },
        abi.session_guard_offset,
        Reading(guard),
        match guard {
            Some(ersc::SESSION_GUARD_POISON) => "the sentinel",
            Some(_) => "clear",
            None => "unreadable",
        },
        Reading(kind),
        Reading(thread),
        thread.map_or("unreadable", handler_for_thread),
        Reading(count),
        handler_for_thread(me),
        HandlersInFlight,
        lock_verdict(kind, thread, count, me),
    ));
}

#[cfg(test)]
mod critical_section_tests {
    use super::critical_section_verdict;

    /// The exact reading that parked the game, from run br-20260916-040126-e719.
    #[test]
    fn the_bounding_box_that_parked_the_game_is_refused() {
        let refusal =
            critical_section_verdict(-1_039_889_336, -1_039_933_411, 0xff7f_ffee_ff7f_ffee);
        assert!(
            refusal.is_some(),
            "the reading that hung run br-20260916-040126-e719 must not be accepted"
        );
    }

    #[test]
    fn a_freshly_initialised_lock_is_accepted() {
        // What `InitializeCriticalSection` leaves behind: free, unowned, no recursion.
        assert_eq!(critical_section_verdict(-1, 0, 0), None);
    }

    #[test]
    fn a_lock_somebody_holds_is_accepted() {
        // The game task tick read 0x178 on the same run.
        assert_eq!(critical_section_verdict(0, 1, 0x178), None);
    }

    #[test]
    fn a_lock_that_claims_recursion_with_no_owner_is_refused() {
        assert!(critical_section_verdict(0, 2, 0).is_some());
        assert!(critical_section_verdict(0, 0, 0x178).is_some());
    }

    #[test]
    fn an_owner_the_size_of_a_pointer_is_refused() {
        assert!(critical_section_verdict(-1, 1, 0x1b8e_a6c4_0000).is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MTX_THREAD_ID_UNOWNED, cancel_row_offered, enter_ersc_callback, inside_ersc_callback,
        lock_verdict,
    };

    /// `_Mtx_plain | _Mtx_try`, what MSVC's `std::mutex` constructor writes.
    const STD_MUTEX: u32 = 0x03;
    /// The same, plus `_Mtx_recursive`: `std::recursive_mutex`.
    const RECURSIVE_MUTEX: u32 = 0x103;
    const US: u32 = 0x1234;
    const SOMEONE_ELSE: u32 = 0x5678;

    #[test]
    fn an_unchanged_reading_publishes_once_and_a_changed_one_publishes_again() {
        use super::{LAST_REPORTED, reading_key};
        use std::sync::atomic::Ordering;
        LAST_REPORTED.store(0, Ordering::SeqCst);
        let a = reading_key(&[1, 2, 3]);
        let b = reading_key(&[1, 2, 4]);
        assert_ne!(a, b, "a changed field changes the key");
        assert_ne!(a, 0, "0 is reserved for the empty latch");
        assert_eq!(
            LAST_REPORTED.swap(a, Ordering::SeqCst),
            0,
            "first reading is new"
        );
        assert_eq!(
            LAST_REPORTED.swap(a, Ordering::SeqCst),
            a,
            "the same reading is a repeat"
        );
        assert_eq!(
            LAST_REPORTED.swap(b, Ordering::SeqCst),
            a,
            "a moved field speaks again"
        );
    }

    #[test]
    fn ersc_draws_its_cancel_row_only_for_the_four_states_its_predicate_lets_through() {
        for state in [0x0e, 0x0f, 0x10, 0x12] {
            assert!(
                cancel_row_offered(state),
                "{state:#x} is in the predicate's gap"
            );
        }
        for state in [0x00, 0x01, 0x0d, 0x11, 0x13, 0x14, 0x15, 0x23] {
            assert!(!cancel_row_offered(state), "{state:#x} should be hidden");
        }
    }

    #[test]
    fn the_ersc_callback_depth_nests_rather_than_latching() {
        assert!(!inside_ersc_callback());
        let outer = enter_ersc_callback();
        assert!(inside_ersc_callback());
        {
            // `request_lobby_list_hook` re-enters our own filter handler.
            let _inner = enter_ersc_callback();
            assert!(inside_ersc_callback());
        }
        assert!(inside_ersc_callback());
        drop(outer);
        assert!(!inside_ersc_callback());
    }

    #[test]
    fn a_read_that_faulted_is_reported_as_a_wrong_address_not_as_a_lock_state() {
        for reading in [
            lock_verdict(None, Some(US), Some(1), US),
            lock_verdict(Some(STD_MUTEX), None, Some(1), US),
            lock_verdict(Some(STD_MUTEX), Some(US), None, US),
        ] {
            assert!(reading.contains("did not read back"), "{reading}");
        }
    }

    #[test]
    fn the_shape_of_the_object_is_judged_before_its_owner() {
        // Both carry our own thread id, but neither object is a mutex.
        let plain = lock_verdict(Some(0x01), Some(US), Some(1), US);
        assert!(plain.contains("cannot be the one"), "{plain}");
        let garbage = lock_verdict(Some(0x55), Some(US), Some(1), US);
        assert!(garbage.contains("not a shape"), "{garbage}");
    }

    #[test]
    fn a_recursive_mutex_cannot_be_the_source_of_the_abort() {
        let reading = lock_verdict(Some(RECURSIVE_MUTEX), Some(US), Some(3), US);
        assert!(reading.contains("recursive"), "{reading}");
    }

    #[test]
    fn our_own_thread_id_in_a_held_mutex_is_the_self_deadlock_reading() {
        let reading = lock_verdict(Some(STD_MUTEX), Some(US), Some(1), US);
        assert!(reading.contains("self-deadlock"), "{reading}");
    }

    #[test]
    fn our_own_thread_id_with_no_recursion_left_is_reported_as_torn_rather_than_settled() {
        let reading = lock_verdict(Some(STD_MUTEX), Some(US), Some(0), US);
        assert!(reading.contains("torn"), "{reading}");
    }

    #[test]
    fn an_unowned_lock_is_reported_free_whichever_field_says_so() {
        for reading in [
            lock_verdict(Some(STD_MUTEX), Some(MTX_THREAD_ID_UNOWNED), Some(0), US),
            lock_verdict(Some(STD_MUTEX), Some(SOMEONE_ELSE), Some(0), US),
        ] {
            assert!(reading.contains("free at this instant"), "{reading}");
        }
    }

    #[test]
    fn a_foreign_owner_is_reported_as_the_reading_that_does_not_explain_the_abort() {
        let reading = lock_verdict(Some(STD_MUTEX), Some(SOMEONE_ELSE), Some(1), US);
        assert!(
            reading.contains("another thread holds the lock"),
            "{reading}"
        );
        assert!(reading.contains("blocks"), "{reading}");
    }
}
