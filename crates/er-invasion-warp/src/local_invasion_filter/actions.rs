//! Driving Seamless's own option actions: cancelling a match, starting a search, and getting a
//! stalled attempt moving again. Nothing here decides which matches deserve it.
//!
//! Every call is the option callback a player's own click invokes, passed `(owner, 0, 1, 1)`
//! because the callee reads `rcx` and nothing else. The questions are whose `this` is safe
//! ([`ersc_owner_or_refuse`], [`synthesized_owner`]), whether the session's lock says the action
//! would survive now, and what to do when an attempt stops progressing ([`watch_for_stall`],
//! [`cancel_stalled_attempt`]). Each refusal leaves the match alone.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use er_invasion_warp_core::local_invasion::RejectReason;

use super::{
    ATTEMPT_DRIVEN, ATTEMPT_VERDICT, AUTO_SEARCH_ARMED, CANCELS, ErscActionFn, FAILED_CONNECTS,
    INVADE_ACTION_REFUSAL_SAID, INVADE_ACTION_UNCALLABLE, INVADE_GUARD_REFUSAL_SAID,
    INVADE_IN_FLIGHT, INVASION_ACTUALLY_HAPPENED, JOIN_IN_FLIGHT, MISMATCHED_ARM_SAID, NoSession,
    OurCall, PENDING_REINVADE, REINVADES, RESTART_BACKOFF, SELF_RECOVERIES, STALL_RECOVERIES,
    STALL_WATCHDOG, SeamlessSession, USE_IN_FLIGHT_SAID, cancel_row_refusal, ersc, ersc_action,
    inside_ersc_callback, lock_shape_refusal, module_backing, not_identified_detail,
    note_state_after_our_action, now_ms, read_session_state, report_lock_preconditions,
    resolve_ersc_abi, resolve_session, session_guard_refuses, session_scan,
};

/// `[rcx + 0x58]` -- the only field ERSC's invade and cancel actions read off their `this` (see
/// `synthesized_owner` for the disassembly).
const OWNER_SESSION_OFFSET: usize = 0x58;

/// What `CSMenuGaitemUseState+0xc` holds when no item is being used: the item id's empty value,
/// `-1`.
const NO_ITEM_IN_USE: u32 = 0xffff_ffff;

/// The `this` to hand an ERSC action, or `None` with the reason logged. Never null: on 2026-09-04
/// `cancel(0, 0, 1, 1)` faulted at `ersc.dll+0x258da` (`context_rcx=0x0`, 0xc0000005) and then 23
/// `0xc0000026` STATUS_INVALID_UNWIND_TARGET at `ntdll.dll+0x669a8`, since MinHook registers no
/// unwind info for its trampolines; the process died with no fatal record and ~128 lingering
/// threads. Not `cfg`-gated: the host build exercises its callers' state machine.
fn ersc_owner_or_refuse(session: &SeamlessSession, what: &str) -> Option<usize> {
    // The identification, not just a guard: a live `_Mtx_internal_imp_t` at `session+0x100` is a
    // much stronger signature than the state field, and the action locks it first (run
    // br-20260908-185557-aa9c: both rejections refused here, `_Type` not an MSVC mutex shape).
    if let Some((module, offset)) = module_backing(session.session) {
        log_refusal_once(
            &OWNER_REFUSAL_SAID,
            format_args!(
                "local-invasion: refusing to drive ERSC's {what} -- the session resolved to \
                 {:#x}, which is {module}+{offset:#x}, inside a loaded module. A session is \
                 allocated; it is never static image data. Handing this to Seamless is what wedged \
                 the game on 2026-09-08: ersc+0x25871 locked a mutex that was really \
                 eldenring.exe+0x3c0cdc0, nothing unlocks a static global, and the main thread \
                 waited until the 30-second stall watchdog fired.",
                session.session
            ),
        );
        return None;
    }
    if let Some(refusal) = lock_shape_refusal(session) {
        // A busy lock is a moment, not a verdict about the pointer, so the suffix depends on which.
        let detail = if refusal.contains("holds the session mutex") {
            "That is the lock being BUSY, not the pointer being wrong: the mutex header read back \
             and carries a shape MSVC's constructors write. It is retried on a later tick."
                .to_owned()
        } else {
            format!(
                "That is the pointer being wrong, not the action: the header at \
                 session+{SESSION_MUTEX_OFFSET:#x} is not one a live session carries, so driving \
                 ersc.dll with it would call into an object that is not a session. See open issue \
                 er-effects-rs-9i0g."
            )
        };
        log_refusal_once(
            &OWNER_REFUSAL_SAID,
            format_args!("local-invasion: refusing to drive ERSC's {what} -- {refusal}. {detail}"),
        );
        return None;
    }
    if session.osm != 0 {
        // The captured owner's `[rcx + 0x58]` must equal the session this tick resolved; a stale
        // one faulted there twice (run `br-20260916-004838-87fe`: `access-violation
        // addr=0x18002585a rcx=0x736046b8 fault_addr=0x73604710`; run `br-20260916-010425-1eb0`:
        // `rcx=0x75bf1d30[unreadable]`), and a readable zero never came back
        // (br-20260916-025336-64fc).
        // SAFETY: fault-closed read of the one field the action dereferences.
        let carried =
            unsafe { er_game_base::mem::safe_read_usize(session.osm + OWNER_SESSION_OFFSET) };
        if carried != Some(session.session) {
            log_refusal_once(
                &OWNER_REFUSAL_SAID,
                format_args!(
                    "local-invasion: not driving ERSC's {what} through the captured owner {:#x} \
                     -- it carries {} at +{OWNER_SESSION_OFFSET:#x}, not the session this tick \
                     resolved ({:#x}), and that field is the only thing both actions dereference. \
                     Falling back to a synthesized owner, which holds the right session there by \
                     construction.",
                    session.osm,
                    match carried {
                        Some(value) => format!("{value:#x}"),
                        None => "nothing readable".to_owned(),
                    },
                    session.session
                ),
            );
            return Some(synthesized_owner(session.session));
        }
        return Some(session.osm);
    }
    // No OSM was found, and one is not needed. See `synthesized_owner`.
    Some(synthesized_owner(session.session))
}

/// A `this` of our own for ERSC's option actions, holding the session where they read it. Both
/// actions were read end to end out of the installed `ersc.dll` (v2.0.1,
/// `scripts/disas-ersc.py --whole`), 0x64 and 0x75 bytes:
///
/// ```text
/// cancel  ersc+0x258d0                     invade  ersc+0x25850
///   mov  rdi, [rcx + 0x58]                   mov  rdi, [rcx + 0x58]
///   lea  rsi, [rdi + 0x100]                  cmp  dword [rdi + 0x150], 1
///   ...  everything else via rdi             ...  everything else via rdi
/// ```
///
/// `rcx` is read exactly once, at `+0x58`; every later access is relative to `rdi`, the session.
/// So to these functions `this` is a box with a session pointer at `+0x58`. Leaked once on
/// purpose: it must outlive every call. (`drive_invade_with_owner` documents a wedge seen through
/// the synthesized owner.)
fn synthesized_owner(session: usize) -> usize {
    /// Big enough to contain the one field ERSC reads, and aligned the way MSVC's `operator new`
    /// would align a real one.
    #[repr(C, align(16))]
    struct OwnerShim([u8; 0x60]);

    let shim = SYNTHESIZED_OWNER.load(Ordering::Acquire);
    let shim = if shim == 0 {
        let fresh = Box::into_raw(Box::new(OwnerShim([0u8; 0x60]))) as usize;
        match SYNTHESIZED_OWNER.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => fresh,
            Err(winner) => {
                // Another thread won. Reclaim ours rather than leaking two.
                drop(unsafe { Box::from_raw(fresh as *mut OwnerShim) });
                winner
            }
        }
    } else {
        shim
    };
    // Rewritten before every use: the session's address changes between matches.
    // SAFETY: `shim` is our own 0x60-byte allocation, live for the process, and
    // `ersc::NEXT_OBJECT_OFFSET + 8` is 0x60.
    unsafe {
        std::ptr::write_unaligned((shim + ersc::NEXT_OBJECT_OFFSET) as *mut usize, session);
    }
    if !SYNTHESIZED_OWNER_SAID.swap(true, Ordering::SeqCst) {
        crate::standalone_log(format_args!(
            "local-invasion: driving ERSC through a synthesized owner at {shim:#x} carrying the \
             session at +{:#x}. Both actions read `rcx` exactly once, at that offset, and work \
             through the session for everything after -- read end to end out of ersc+0x258d0 \
             (0x64 bytes) and ersc+0x25850 (0x75 bytes). Seamless's own menu object is not \
             required and is no longer looked for (er-effects-rs-9i0g).",
            ersc::NEXT_OBJECT_OFFSET
        ));
    }
    shim
}

/// The process-lifetime shim allocation, or 0 before it is made.
static SYNTHESIZED_OWNER: AtomicUsize = AtomicUsize::new(0);
/// Said once, not per rejected match.
static SYNTHESIZED_OWNER_SAID: AtomicBool = AtomicBool::new(false);

/// One line per run of ticks that declined an armed search for a non-idle session.
static REINVADE_NOT_IDLE_SAID: AtomicBool = AtomicBool::new(false);

/// Latch for the identification refusal above, so a wrong pointer says so once rather than per frame.
static OWNER_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);

/// Where the session's `std::mutex` starts (the refusal message quotes it): `guard == mutex +
/// _Count`, and `_Count` is at `+0x4c` of an `_Mtx_internal_imp_t`.
const SESSION_MUTEX_OFFSET: usize = 0x100;

/// One line per distinct refusal, not one per frame (keyed on the text).
pub(super) fn log_refusal_once(latch: &Mutex<Option<String>>, message: std::fmt::Arguments<'_>) {
    let text = format!("{message}");
    let mut guard = match latch.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if guard.as_deref() == Some(text.as_str()) {
        return;
    }
    crate::standalone_log(format_args!("{text}"));
    *guard = Some(text);
}

static INVADE_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);
static STALLED_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);

/// Arm a search without insisting the session is resolvable this frame: the game task re-resolves
/// every tick, and [`drive_pending_reinvade`] re-checks idleness and the owner before driving. Both
/// flags are needed: `PENDING_REINVADE` is drained and `AUTO_SEARCH_ARMED` is checked first.
#[cfg(windows)]
pub fn arm_invade_request(why: &str) -> bool {
    // A new search starts at the player's own tile.
    crate::lobby_publish::restart_search_ladder();
    // Take the first rung here, so the opening banner names where the search is looking (the
    // Steam filter detour does not run while Seamless searches).
    crate::lobby_publish::advance_search_place();
    AUTO_SEARCH_ARMED.store(true, Ordering::SeqCst);
    PENDING_REINVADE.store(true, Ordering::SeqCst);
    crate::standalone_log(format_args!(
        "local-invasion: a search was armed for {why} -- it runs on the next game tick that can \
         resolve the session and finds it idle, rather than being refused for the state of this \
         one frame."
    ));
    true
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn arm_invade_request(_why: &str) -> bool {
    false
}

/// Arm a search for the next game tick, from outside this DLL (backs
/// `er_invasion_warp_request_invade`).
#[cfg(windows)]
pub fn request_invade() -> bool {
    // The session is reported, not required: it is unresolvable for a while after a map change,
    // and `drive_pending_reinvade` re-resolves every tick.
    if let Err(cause) = resolve_session() {
        crate::standalone_log(format_args!(
            "local-invasion: a search was requested from outside this DLL while no session was \
             resolvable ({cause:?}) -- arming it anyway, for the first tick that can resolve one."
        ));
    }
    arm_invade_request("a request from outside this DLL")
}

/// Start the search now, on the calling thread, instead of arming it for the game tick. Only from
/// a frame Seamless drove into: arming from inside one deadlocked against the game's goods path
/// holding the session mutex (run `br-20260909-234803-535c`, 122 threads,
/// `cpu_ticks_in_3000ms=9`). From a game-task tick, use [`request_invade`].
#[cfg(windows)]
pub fn drive_invade_inline(why: &str) -> bool {
    let Ok(session) = resolve_session() else {
        return false;
    };
    if read_session_state(session.abi, session.session) != Some(session.abi.state_idle) {
        return false;
    }
    if session_guard_refuses(session.abi, session.session).is_some() {
        return false;
    }
    let Some(invade) = ersc_action(
        session.abi,
        session.abi.invade_action_rva,
        session.abi.invade_prologue,
    ) else {
        return false;
    };
    let Some(owner) = ersc_owner_or_refuse(&session, why) else {
        return false;
    };
    if let Some(refusal) = lock_shape_refusal(&session) {
        crate::standalone_log(format_args!(
            "local-invasion: declining to start the search inline ({why}) -- {refusal}"
        ));
        return false;
    }
    let _call = OurCall::enter();
    // SAFETY: byte-verified action address for the recognised build, called with the owner
    // `ersc_owner_or_refuse` validated, on the thread Seamless is already on.
    unsafe { invade(owner, 0, 1, 1) };
    drop(_call);
    // A search this DLL drove is one it watched begin, so it owns the loop.
    AUTO_SEARCH_ARMED.store(true, Ordering::SeqCst);
    note_state_after_our_action(session, why);
    crate::standalone_log(format_args!(
        "local-invasion: started the search inline ({why}) on the calling thread -- one entrant,          so it cannot contend with the game's own goods path the way an armed request did"
    ));
    true
}

/// [`drive_invade_inline`], but through the real option-menu object the caller has. Through a
/// synthesized owner the game wedged (run `br-20260910-000334-453e`: 122 threads,
/// `cpu_ticks_in_3000ms=8`), `INFERRED` because the box satisfies only the action's reads on the way
/// in; the Frida prototype passed `show`'s object and never wedged. The owner is validated (`+0x58`
/// a session in a defined state, idle, sane lock shape).
#[cfg(windows)]
pub fn drive_invade_with_owner(owner: usize, why: &str) -> bool {
    if owner == 0 {
        return false;
    }
    let Some(abi) = resolve_ersc_abi() else {
        return false;
    };
    // The one hop the actions make.
    let Some(session) =
        (unsafe { er_game_base::mem::safe_read_usize(owner + ersc::NEXT_OBJECT_OFFSET) })
            .filter(|session| *session != 0)
    else {
        return false;
    };
    if read_session_state(abi, session) != Some(abi.state_idle) {
        return false;
    }
    if session_guard_refuses(abi, session).is_some() {
        return false;
    }
    let resolved = SeamlessSession {
        osm: owner,
        session,
        abi,
    };
    if let Some(refusal) = lock_shape_refusal(&resolved) {
        crate::standalone_log(format_args!(
            "local-invasion: declining to drive ERSC through the handed-in owner 0x{owner:x} \
             ({why}) -- {refusal}"
        ));
        return false;
    }
    let Some(invade) = ersc_action(abi, abi.invade_action_rva, abi.invade_prologue) else {
        return false;
    };
    let _call = OurCall::enter();
    // SAFETY: byte-verified action for the recognised build, called with the real menu object the
    // caller observed, on the thread Seamless is already on -- the Frida prototype's exact shape.
    unsafe { invade(owner, 0, 1, 1) };
    drop(_call);
    note_state_after_our_action(resolved, why);
    crate::standalone_log(format_args!(
        "local-invasion: drove ERSC invade through the REAL menu object 0x{owner:x} ({why}), \
         session 0x{session:x} -- no synthesized owner, one entrant, same as the Frida prototype"
    ));
    true
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn drive_invade_with_owner(_owner: usize, _why: &str) -> bool {
    false
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn drive_invade_inline(_why: &str) -> bool {
    false
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn request_invade() -> bool {
    false
}

/// Can the invade action be called at all right now, reporting each transition once in both
/// directions (see `INVADE_ACTION_UNCALLABLE`).
///
/// Callable is not searching: from the game task, `ersc+0x25850` moves the session to `0x0e` with
/// no Steam traffic (run br-20260916-145227-68b5, all 38 matchmaking slots at zero). The one run
/// that queried (br-20260916-100817-3fe0) called it inside Seamless's own dialog, so the calling
/// context decides; neither the game task nor a Frida call from
/// `CS::FeSystemAnnounceView::Update` queries (bd
/// seamless-state-0x0e-alone-does-not-make-it-query-steam).
fn invade_action_callable(abi: &ersc::Abi) -> bool {
    let callable = {
        // Inside an ersc callback is a temporary refusal, not a broken build: do not latch.
        if inside_ersc_callback() {
            return !INVADE_ACTION_UNCALLABLE.load(Ordering::SeqCst);
        }
        ersc_action(abi, abi.invade_action_rva, abi.invade_prologue).is_some()
    };
    if callable {
        if INVADE_ACTION_UNCALLABLE.swap(false, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "local-invasion: the invade action reads as itself again -- the hunt can restart \
                 searches from here"
            ));
        }
        return true;
    }
    if !INVADE_ACTION_UNCALLABLE.swap(true, Ordering::SeqCst) {
        crate::standalone_log(format_args!(
            "local-invasion: not restarting the search -- ersc+{:#x} does not hold the bytes this module measured, so the invade action cannot be called. Expected {:02x?}, read {:02x?}. Cancelling still works, it reads a different entry.",
            abi.invade_action_rva,
            abi.invade_prologue,
            super::ersc_module_base()
                .map(|base| {
                    // Byte at a time: the fault-closed reader has no slice form.
                    (0..abi.invade_prologue.len())
                        .map(|i| unsafe {
                            er_game_base::mem::safe_read_u8(base + abi.invade_action_rva + i)
                                .unwrap_or(0)
                        })
                        .collect::<Vec<u8>>()
                })
                .unwrap_or_default(),
        ));
    }
    false
}

/// Queue the restart of a search this DLL cancelled or lost, unless `auto_reinvade` is off (then
/// the loop is disarmed). Every automatic restart goes through here; `arm_invade_request` is the
/// player's own search. Returns whether a restart was queued.
pub(super) fn rearm_reinvade(arm_search: bool) -> bool {
    let enabled = super::current_config_snapshot()
        .map(|config| config.auto_reinvade)
        .unwrap_or(true);
    if !enabled {
        AUTO_SEARCH_ARMED.store(false, Ordering::SeqCst);
        PENDING_REINVADE.store(false, Ordering::SeqCst);
        if !REINVADE_OFF_SAID.swap(true, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "local-invasion: auto_reinvade = false -- the search is not restarted, so Seamless's \
                 invade action is not called; the player starts the next search with the item."
            ));
        }
        return false;
    }
    if arm_search {
        AUTO_SEARCH_ARMED.store(true, Ordering::SeqCst);
    }
    PENDING_REINVADE.store(true, Ordering::SeqCst);
    true
}

/// Said-once latch for [`rearm_reinvade`] declining.
static REINVADE_OFF_SAID: AtomicBool = AtomicBool::new(false);

/// Fire the queued re-invade once the session is genuinely idle. Disarms before calling, so a
/// session that fails to leave idle costs one extra invade at most.
pub(super) fn drive_pending_reinvade(session: SeamlessSession) {
    let pending = PENDING_REINVADE.load(Ordering::SeqCst);
    let armed = AUTO_SEARCH_ARMED.load(Ordering::SeqCst);
    if !pending || !armed {
        // Said once, only for one flag without the other at idle (`pending=false armed=true` is
        // also an ordinary in-flight search).
        let idle = read_session_state(session.abi, session.session) == Some(session.abi.state_idle);
        if idle && (pending != armed) && !MISMATCHED_ARM_SAID.swap(true, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "local-invasion: an armed search is not being driven and never will be --                  pending={pending} armed={armed}. Something cleared one flag without the other                  after the request was made; opening Seamless's own menu is the usual cause."
            ));
        }
        return;
    }
    MISMATCHED_ARM_SAID.store(false, Ordering::SeqCst);
    // ERSC's own precondition, checked so a no-op call is not counted as a restart.
    let state = read_session_state(session.abi, session.session);
    if state != Some(session.abi.state_idle) {
        // Said once: an accepted request that is never acted on must say why.
        if !REINVADE_NOT_IDLE_SAID.swap(true, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "local-invasion: an armed search is not being driven -- the resolved session reads                  {} and the invade action only runs from {:#04x} idle. The request stays pending                  and is retried; if this is the last word in the log, the resolved pointer is not                  a session that ever goes idle.",
                match state {
                    Some(value) => format!("{value:#04x}"),
                    None => "unreadable".to_owned(),
                },
                session.abi.state_idle
            ));
        }
        return;
    }
    REINVADE_NOT_IDLE_SAID.store(false, Ordering::SeqCst);
    // Not while the player is still using something: the game's goods path takes the session mutex
    // inside `ersc.dll` during a use (both hard locks followed a finger press by one tick; the one
    // call that returned, br-20260916-030928-9e37, had no use in flight).
    // `CSMenuGaitemUseState+0xc` is the game's own record of the use in flight.
    #[cfg(windows)]
    // `-1` is the field's empty value, not an item.
    if let Some(item) = unsafe { crate::lynchpin_use::item_in_use() }
        && item != NO_ITEM_IN_USE
    {
        if !USE_IN_FLIGHT_SAID.swap(true, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "local-invasion: holding the armed search while item {item:#x} is still being \
                 used -- the game's own goods path is inside ersc.dll with the session mutex, and \
                 driving into that window is what blocked every previous attempt. The request \
                 stays armed and goes on the first tick after the use completes."
            ));
        }
        return;
    }
    #[cfg(windows)]
    USE_IN_FLIGHT_SAID.store(false, Ordering::SeqCst);
    // Both bails below say so (see `ATTEMPT_DRIVEN`).
    if let Some(refusal) = session_guard_refuses(session.abi, session.session) {
        PENDING_REINVADE.store(false, Ordering::SeqCst);
        log_refusal_once(
            &INVADE_GUARD_REFUSAL_SAID,
            format_args!(
                "local-invasion: an armed search was dropped before it could be driven --                  {refusal:?}. No attempt was made, so nothing the loop counts after this is an                  attempt either."
            ),
        );
        say_the_search_was_dropped();
        return;
    }
    let Some(invade) = ersc_action(
        session.abi,
        session.abi.invade_action_rva,
        session.abi.invade_prologue,
    ) else {
        PENDING_REINVADE.store(false, Ordering::SeqCst);
        log_refusal_once(
            &INVADE_ACTION_REFUSAL_SAID,
            format_args!(
                "local-invasion: an armed search was dropped because ersc+{:#x} would not hand                  out its invade action. No attempt was made.",
                session.abi.invade_action_rva
            ),
        );
        say_the_search_was_dropped();
        return;
    };
    PENDING_REINVADE.store(false, Ordering::SeqCst);
    let Some(owner) = ersc_owner_or_refuse(&session, "invade") else {
        return;
    };
    report_lock_preconditions(&session, owner, "invade");
    if let Some(refusal) = lock_shape_refusal(&session) {
        log_refusal_once(
            &INVADE_REFUSAL_SAID,
            format_args!(
                "local-invasion: not restarting the search -- {refusal}. The reading this refused \
                 on is in the line immediately above."
            ),
        );
        say_the_search_was_dropped();
        return;
    }
    // Off the game's thread, because this call may block: it hard-locked the game on run
    // br-20260916-014344-dc40 with every precondition clear and the mutex reading free one
    // instruction earlier. One worker at a time, so a blocked one does not stack per round.
    if INVADE_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        crate::standalone_log(format_args!(
            "local-invasion: not restarting the search -- the previous invade call has not \
             returned from ersc.dll yet. It is waiting on a lock rather than failing, and \
             starting a second would queue behind it."
        ));
        return;
    }
    let invade_address = invade as usize;
    let osm = session.osm;
    let session_address = session.session;
    let abi = session.abi;
    let spawned = std::thread::Builder::new()
        .name("er-invasion-warp invade".to_owned())
        .spawn(move || {
            let session = SeamlessSession {
                osm,
                session: session_address,
                abi,
            };
            {
                let _call = OurCall::enter();
                // Before the call: an attempt in flight is still an attempt.
                ATTEMPT_DRIVEN.store(true, Ordering::SeqCst);
                // SAFETY: `ersc_action` verified this address against the prologue for the
                // supported build, and `owner` was read back before the caller released the game
                // thread. The arguments are the ones `ersc+0x25850` reads.
                unsafe {
                    core::mem::transmute::<usize, ErscActionFn>(invade_address)(owner, 0, 1, 1)
                };
            }
            INVADE_IN_FLIGHT.store(false, Ordering::SeqCst);
            // Claim the searching state before the tracer reads it as the user's press.
            note_state_after_our_action(session, "restart search");
            let count = REINVADES.fetch_add(1, Ordering::SeqCst) + 1;
            crate::standalone_log(format_args!(
                "local-invasion: search restarted automatically (#{count}) -- press Cancel search \
                 yourself to stop"
            ));
        });
    if spawned.is_err() {
        INVADE_IN_FLIGHT.store(false, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "local-invasion: could not start the thread that drives ERSC's invade, so this \
             restart is skipped. The hunt stays armed and the next tick tries again."
        ));
    }
}

/// Re-arm the search when an attempt died without us cancelling it (2026-08-06: six of ten
/// `0x15 -> 0x22` unwinds in one session were not ours). The loop runs until the player stops it.
/// A successful join unwinds the same way (`0x15 -> 0x22 -> 0x23 -> 0x00`), so the disarm comes
/// from `INVASION_ACTUALLY_HAPPENED`, what the engine did.
pub(super) fn arm_self_recovery(session: SeamlessSession) {
    if !AUTO_SEARCH_ARMED.load(Ordering::SeqCst) || PENDING_REINVADE.load(Ordering::SeqCst) {
        return;
    }
    if read_session_state(session.abi, session.session) != Some(session.abi.state_idle) {
        return;
    }
    // An invasion that happened is not an attempt that died (2026-08-17: a restart during the
    // loading screen home left the player coloured as an invader with a `[Unknown]` name popup).
    if INVASION_ACTUALLY_HAPPENED.swap(false, Ordering::SeqCst) {
        AUTO_SEARCH_ARMED.store(false, Ordering::SeqCst);
        if let Ok(mut backoff) = RESTART_BACKOFF.lock() {
            backoff.stand_down();
        }
        crate::standalone_log(format_args!(
            "local-invasion: that attempt became a real invasion (the session reached \
             LobbyState::Client) -- NOT restarting the hunt. Use the lynchpin again when you want \
             another one"
        ));
        return;
    }
    // Asked here, where the re-arm is decided, so an uncallable action cannot spin.
    if !invade_action_callable(session.abi) {
        return;
    }
    // Back off after instant refusals (2026-08-06: eleven restarts in 38.9s during an area
    // transition); a real search is paced by Seamless's own ~15s retry.
    {
        let now = now_ms();
        let Ok(mut backoff) = RESTART_BACKOFF.lock() else {
            return;
        };
        let delay = backoff.attempt_ended(now);
        if !backoff.may_restart(now) {
            // Held; later ticks re-check without adding penalty.
            if delay > 0 {
                crate::standalone_log(format_args!(
                    "local-invasion: that attempt was refused in under a second (#{} in a row) -- \
                     waiting {delay}ms before searching again, so a passing refusal does not turn \
                     into a query storm. The hunt is still on.",
                    backoff.consecutive()
                ));
            }
            return;
        }
    }
    // A decline is not an attempt (see `ATTEMPT_DRIVEN`): retry without counting or moving the
    // ladder.
    if !ATTEMPT_DRIVEN.swap(false, Ordering::SeqCst) {
        rearm_reinvade(false);
        return;
    }
    if !rearm_reinvade(false) {
        return;
    }
    // This place found nobody: the only thing that moves the ladder.
    #[cfg(windows)]
    crate::lobby_publish::advance_search_place();
    let count = SELF_RECOVERIES.fetch_add(1, Ordering::SeqCst) + 1;
    crate::standalone_log(format_args!(
        "local-invasion: the attempt ended without us cancelling it (#{count}) -- restarting the \
         search, because you have not stopped hunting. Press Cancel search yourself to stop"
    ));
}

/// Cancel an attempt that has stopped progressing (Seamless does not auto-cancel these), with the
/// same "Cancel search" the player could press; the hunt continues.
fn cancel_stalled_attempt(session: SeamlessSession, state: u32, held_ms: u64) {
    cancel_stalled_attempt_inner(session, state, held_ms, false);
}

/// Host-side stub: there is no ERSC action to drive off the game.
#[cfg(not(windows))]
pub(super) fn cancel_stalled_attempt_inner(
    _session: SeamlessSession,
    _state: u32,
    _held_ms: u64,
    _engine_has_no_session: bool,
) {
}

/// [`cancel_stalled_attempt`], optionally where Seamless hides its own Cancel row.
/// `engine_has_no_session` unlocks that: with `lobbyState == None`, no outstanding RPC and both
/// phase timers clear, `DisconnectCleanup` has run and no live session is left to protect (run
/// br-20260910-022111-750c: five refusals at state `0x16` while the player stayed stuck). The
/// guard-poison and mutex-shape refusals are never relaxed.
#[cfg(windows)]
pub(super) fn cancel_stalled_attempt_inner(
    session: SeamlessSession,
    state: u32,
    held_ms: u64,
    engine_has_no_session: bool,
) {
    if session_guard_refuses(session.abi, session.session).is_some() {
        return;
    }
    let Some(cancel) = ersc_action(
        session.abi,
        session.abi.cancel_action_rva,
        session.abi.cancel_prologue,
    ) else {
        return;
    };
    let Some(owner) = ersc_owner_or_refuse(&session, "cancel") else {
        return;
    };
    report_lock_preconditions(&session, owner, "cancel (stalled attempt)");
    if let Some(refusal) = lock_shape_refusal(&session) {
        log_refusal_once(
            &STALLED_REFUSAL_SAID,
            format_args!(
                "local-invasion: not cancelling the stalled attempt -- {refusal}. The reading this \
                 refused on is in the line immediately above."
            ),
        );
        return;
    }
    // Where the Cancel row is withdrawn, drive the other row: `OPTIONSELECT_LEAVEWORLD`
    // (`ersc+0x259d0`, menu 3's only row) is hidden by `ersc+0x26ac0` only at idle, so it is drawn
    // wherever Cancel's `ersc+0x26b40` withdraws, `0x16` included. Both take the session mutex,
    // write `0x23` to `session+0x150` and unlock.
    let mut action = cancel;
    let mut what = "cancel";
    if let Some(refusal) = cancel_row_refusal(&session) {
        let leave_world = ersc_action(
            session.abi,
            session.abi.leave_world_action_rva,
            session.abi.leave_world_prologue,
        );
        match leave_world {
            // `Leave world` is itself withdrawn at idle, and there is nothing to leave from there.
            Some(leave) if state != session.abi.state_idle => {
                action = leave;
                what = "leave world";
                crate::standalone_log(format_args!(
                    "local-invasion: {refusal} -- driving OPTIONSELECT_LEAVEWORLD instead, which \
                     ERSC does draw in this state and which performs the same 0x23 transition."
                ));
            }
            _ => {
                if !engine_has_no_session {
                    log_refusal_once(
                        &STALLED_REFUSAL_SAID,
                        format_args!(
                            "local-invasion: not cancelling the stalled attempt -- {refusal}"
                        ),
                    );
                    return;
                }
                crate::standalone_log(format_args!(
                    "local-invasion: driving the cancel anyway -- {refusal}, and \
                     OPTIONSELECT_LEAVEWORLD did not resolve either. The engine has already torn \
                     its session down, so there is no live session for that predicate to protect \
                     and leaving it alone strands the player."
                ));
            }
        }
    }
    let _call = OurCall::enter();
    unsafe { action(owner, 0, 1, 1) };
    drop(_call);
    note_state_after_our_action(session, what);
    if AUTO_SEARCH_ARMED.load(Ordering::SeqCst) {
        rearm_reinvade(false);
    }
    let count = STALL_RECOVERIES.fetch_add(1, Ordering::SeqCst) + 1;
    crate::standalone_log(format_args!(
        "local-invasion: connection stalled at state {state:#04x} for {held_ms}ms (#{count}) -- \
         cancelled it. Seamless does not auto-cancel these, and a healthy handshake takes under \
         two seconds"
    ));
}

/// Feed the session state to the stall detector and act on what it says. `SEARCHING` is unbounded
/// by nature and never timed; only the brief handshake steps are.
pub(super) fn watch_for_stall(session: SeamlessSession) {
    // Only while hunting: a successful join walks the same states as a cancel, and timing it
    // cancelled an accepted invasion five seconds in (2026-08-06, held at 0x15 loading the host's
    // world).
    if !AUTO_SEARCH_ARMED.load(Ordering::SeqCst) {
        if let Ok(mut guard) = STALL_WATCHDOG.lock() {
            guard.stand_down();
        }
        // The backoff stands down here, once for every disarm site, so a stopped hunt hands no
        // penalty to the next.
        if let Ok(mut backoff) = RESTART_BACKOFF.lock() {
            backoff.stand_down();
        }
        return;
    }
    let Some(state) = read_session_state(session.abi, session.session) else {
        return;
    };
    let now_ms = now_ms();
    let action = {
        let mut guard = match STALL_WATCHDOG.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.observe(state, now_ms)
    };
    if action == Some(crate::stall_watchdog::StallAction::CancelAndResearch) {
        cancel_stalled_attempt(session, state, crate::stall_watchdog::STALL_THRESHOLD_MS);
    }
}

/// Which phase of an attempt a raw session state is, for the connect deadline. An allowlist: a
/// blocklist made every unmeasured state timeable, and on run br-20260915-025202-c779:
///
/// ```text
///   0x14 -> 0x16  held 124ms          <- the player is now in the host's world
///   the connection at state 0x0016 has not landed in 1500ms -- calling it lost
///   ERSC would draw its own Cancel row: no  -- driving OPTIONSELECT_LEAVEWORLD instead
/// ```
///
/// `0x16` is a successful invasion (313 attempts dwelt there 771ms to 465 s), and timing it tore
/// the player out and hard-locked the game. Anything not listed is [`Phase::Idle`].
///
/// The timed set is `lock_report::cancel_row_offered` minus searching (`0x0f`, `0x10`, `0x12`):
/// Seamless's own Cancel-row predicate, so any action taken is a button the player was offered.
/// Searching is unbounded (one search sat 280 s); see [`Phase::Searching`].
pub(super) fn connect_phase(
    abi: &ersc::Abi,
    state: u32,
) -> er_invasion_warp_core::attempt_verdict::Phase {
    use er_invasion_warp_core::attempt_verdict::Phase;
    // First: a successful invasion unwinds through the same states a dead one does.
    if INVASION_ACTUALLY_HAPPENED.load(Ordering::SeqCst) {
        return Phase::Arrived;
    }
    // Never timed, though the predicate names it.
    if state == abi.state_searching {
        return Phase::Searching;
    }
    if super::lock_report::cancel_row_offered(state) {
        return Phase::Connecting;
    }
    // Everything else, measured or not, is left alone.
    Phase::Idle
}

/// Call a connect lost once it outlives every success on record, then tell the player and cancel
/// it. Across 262 runs no success took longer than 441ms from the match and no failure resolved
/// sooner than 2346ms ([`er_invasion_warp_core::attempt_verdict`] has the table). Only connects in
/// the Cancel-row set are timed (`0x12`, where dead connects sit, is in it), and the arming gate is
/// [`watch_for_stall`]'s.
pub(super) fn watch_for_failed_connect(session: SeamlessSession) {
    if !AUTO_SEARCH_ARMED.load(Ordering::SeqCst) {
        // Reset, so a part-elapsed deadline does not carry into the next hunt.
        if let Ok(mut guard) = ATTEMPT_VERDICT.lock() {
            *guard = er_invasion_warp_core::attempt_verdict::AttemptVerdict::new();
        }
        return;
    }
    let Some(state) = read_session_state(session.abi, session.session) else {
        return;
    };
    let phase = connect_phase(session.abi, state);
    let verdict = {
        let mut guard = match ATTEMPT_VERDICT.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.observe(now_ms(), phase)
    };
    if verdict != Some(er_invasion_warp_core::attempt_verdict::Verdict::Failed) {
        return;
    }
    let attempt = FAILED_CONNECTS.fetch_add(1, Ordering::SeqCst) + 1;
    crate::standalone_log(format_args!(
        "local-invasion: the connection at state {state:#06x} has not landed in {}ms, and no \
         invasion on record has ever taken longer than 441ms from the match (n=313). Calling it \
         lost and cancelling, so the hunt can restart now instead of after Seamless's timeout.",
        er_invasion_warp_core::attempt_verdict::CONNECT_DEADLINE_MS
    ));
    // No failure banner: the deadline cannot tell a slow connect from a dead one (see below).
    explain_if_hunt_is_emptying_the_pool(attempt);
    // Defence in depth: outside the Cancel-row set the phase mapping was wrong, and the
    // `OPTIONSELECT_LEAVEWORLD` fallback would tear the player out of a live invasion.
    if !super::lock_report::cancel_row_offered(state) {
        crate::standalone_log(format_args!(
            "local-invasion: not cancelling after all -- state {state:#06x} is outside the set \
             ERSC draws its own Cancel row for, so the deadline judged a state it should never \
             have been timing. The banner stands; nothing was driven."
        ));
        return;
    }
    // The deadline reports and no longer cancels: it came from this mod's own runs (n=313, slowest
    // success 441ms), so it describes connects the mod was shaping, and cancelling killed connects
    // still in progress. Restoring the action needs a dwell distribution measured with this mod not
    // driving (`--without er-invasion-warp`).
    let _ = cancel_stalled_attempt;
}

/// Per-site latches for [`log_refusal_once`]. Separate so a cancel refusal cannot silence an invade
/// one that happens to read the same.
static CANCEL_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);
/// Drive ERSC's own "Cancel search" for a rejected match: the option callback the user's click
/// calls, with `(OSM, 0, 1, 1)` (the action reads `rcx` only). Returns whether Seamless was driven;
/// `false` means the match stands and the player must not be told it was rejected.
pub(super) fn cancel_match(reason: RejectReason) -> bool {
    let session = match resolve_session() {
        Ok(session) => session,
        Err(cause) => {
            // Latched: the retry re-arms this every tick.
            log_refusal_once(
                &CANCEL_REFUSAL_SAID,
                format_args!(
                    "local-invasion: cannot cancel ({reason:?}) -- {cause:?}, so the match is LEFT \
                 ALONE and will land wherever the server sent it{}",
                    match cause {
                        NoSession::SessionNotIdentified => not_identified_detail(),
                        _ => "",
                    }
                ),
            );
            return false;
        }
    };
    if let Some(why) = session_guard_refuses(session.abi, session.session) {
        crate::standalone_log(format_args!(
            "local-invasion: cannot cancel ({reason:?}) -- {why}. Leaving the session alone rather \
             than tripping its abort path"
        ));
        return false;
    }
    let Some(cancel) = ersc_action(
        session.abi,
        session.abi.cancel_action_rva,
        session.abi.cancel_prologue,
    ) else {
        return false;
    };
    let Some(owner) = ersc_owner_or_refuse(&session, "cancel") else {
        return false;
    };
    report_lock_preconditions(&session, owner, "cancel");
    if let Some(refusal) = lock_shape_refusal(&session) {
        log_refusal_once(
            &CANCEL_REFUSAL_SAID,
            format_args!(
                "local-invasion: cannot cancel ({reason:?}) -- {refusal}. The match is LEFT ALONE. \
                 The reading this refused on is in the line immediately above."
            ),
        );
        return false;
    }
    // Reported, never obeyed: this is ERSC's hide-predicate at `ersc+0x26b40` (a UI rule), and the
    // cancel action at `ersc+0x258d0` has no state precondition (locks `session+0x100`, compares
    // `[session+0x14c]` against `0x7fffffff`, writes `0x23`). A Frida-driven cancel succeeded eight
    // times from `0x16` to `0x23` on 2026-09-08.
    if let Some(note) = cancel_row_refusal(&session) {
        log_refusal_once(
            &CANCEL_REFUSAL_SAID,
            format_args!(
                "local-invasion: cancelling ({reason:?}) from a state Seamless would not have \
                 drawn its own Cancel row in -- {note}. Driving it anyway: the action itself has \
                 no state precondition, and this state is measured to cancel cleanly."
            ),
        );
    }
    // An idle session while a join is in flight cannot be the real one (run
    // br-20260909-000018-d691), so the cache is dropped here, while the rejection is still live
    // for the sweeper, not at the verdict.
    if read_session_state(session.abi, session.session) == Some(session.abi.state_idle)
        && JOIN_IN_FLIGHT.load(Ordering::SeqCst)
    {
        crate::standalone_log(format_args!(
            "local-invasion: dropping the cached session at {:#x} -- it reads idle while a join \
             is in flight, which the real session cannot do. The sweeper looks again; the \
             rejection stays armed meanwhile.",
            session.session
        ));
        // Windows-only: the scan it invalidates does not exist on the host.
        #[cfg(windows)]
        session_scan::invalidate_cached_session();
        return false;
    }
    // No gate on `join-progress`: run br-20260910-012622-fd23 had all four cancels read
    // `Progressing`, two settling in ~1.6s and two in ~30.2s. The 30s is spent inside `0x23`
    // afterwards: the fast ones passed `lobby=7 proto=1 joinCheck=30.0 -> proto=2 joinCheck=29.7`;
    // the slow ones never reached `lobby=7` and sat out the full 30.0s. `joinCheck`/`waitInit` are
    // f32 seconds (no `30000` immediate exists in ersc's `.text`).
    let _call = OurCall::enter();
    unsafe { cancel(owner, 0, 1, 1) };
    drop(_call);
    note_state_after_our_action(session, "cancel");
    let fired = CANCELS.fetch_add(1, Ordering::SeqCst) + 1;
    // Search again once the session settles: armed here, fired from the tick (ERSC's own tick does
    // not run while idle). Unconditional for a rejection, whoever started the search: the
    // `0x01 -> 0x0e` edge the tracker arms on took 38ms on run br-20260909-233549-72f5, inside one
    // tick at 40fps.
    //
    // `RejectReason::PlayerStopped` is the player saying stop: disarm explicitly, since anything
    // that armed between `stand_down_hunt` and this cancel would outlive the stop (run
    // `br-20260918-032135-4b68`: a `Nearby only` call-off re-armed, `hunt_target` answered
    // `no_finger`, and an unnarrowed, unjudged Seamless invasion followed).
    if reason == RejectReason::PlayerStopped {
        AUTO_SEARCH_ARMED.store(false, Ordering::SeqCst);
        PENDING_REINVADE.store(false, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "local-invasion: cancelled the search you stopped (#{fired}) -- the session returns to \
             idle and stays there. Nothing restarts it: this cancel is the player's stop, not a \
             rejected destination, and the loop is left disarmed the way `stand_down_hunt` asked."
        ));
        return true;
    }
    if !rearm_reinvade(true) {
        crate::standalone_log(format_args!(
            "local-invasion: cancelled rejected match (#{fired}) -- session returns to idle and \
             stays there, because auto_reinvade is off."
        ));
        return true;
    }
    crate::standalone_log(format_args!(
        "local-invasion: cancelled rejected match (#{fired}) -- session returns to idle and the \
         search restarts automatically. Press Cancel search yourself, or open Seamless's own menu, \
         to stand the loop down."
    ));
    true
}

/// How many connects in a row must die before hunt is named as the likely reason.
const HUNT_EMPTY_POOL_STREAK: u32 = 3;

/// Say, once per streak, that hunt is probably why nothing lands: its filter key is published only
/// by this DLL, so with nobody else running it every entry is stale (2026-09-15: with hunt on every
/// attempt died at the deadline; with it off the next one invaded).
fn explain_if_hunt_is_emptying_the_pool(attempt: u32) {
    if attempt != HUNT_EMPTY_POOL_STREAK {
        return;
    }
    let Some(config) = super::current_config() else {
        return;
    };
    if !config.hunt {
        return;
    }
    crate::standalone_log(format_args!(
        "local-invasion: {attempt} connects in a row have died at the deadline with hunt on. Hunt \
         filters the lobby query on a key only this DLL publishes, so the only hosts it can match \
         are ones running this build -- if nobody else is, every entry it finds is stale and no \
         connection can land. This is hunt working as designed against an empty pool, not a \
         failure of the connection. Set hunt = false in er-invasion-warp.toml to match everybody \
         again; note that prefilter_radius only acts inside the hunt-filtered query, so it goes \
         inert with it."
    ));
}

/// Put the dropped search on the banner, gated on the same notice option as every other message,
/// so a dropped search does not look like one quietly running.
#[cfg(not(windows))]
fn say_the_search_was_dropped() {}

#[cfg(windows)]
fn say_the_search_was_dropped() {
    let notice = crate::local_invasion_filter::current_config_snapshot()
        .is_none_or(|config| config.reject_notice);
    crate::local_invasion_filter::banner::announce_cannot_search(notice);
}
