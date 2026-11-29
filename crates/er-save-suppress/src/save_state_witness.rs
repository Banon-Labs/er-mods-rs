// Who abandoned the save: names the frame in which `GameMan.saveState` leaves 1 while the SL device
// still holds the save request (the orphan state of `save_orphan_drain.rs`).
//
// Exactly three writes can take `saveState` out of 1 while leaving `iodev+0x10` populated (1.16.2
// decompiles; names are the 2.7.2.0 functions):
//
//  1. `FUN_14067a480` -> `FUN_140e715e0` returns 4 on the spot when `iodev+0x18 == 0` (a load's
//     field, 0 for the whole life of a save) and releases nothing; the wrapper then writes
//     `saveState = 0` for any answer but 0 or 1. Needs no other state.
//  2. `FUN_14067a480`'s own first branch writes `saveState = 3` when `GameMan+0xdd0` is a non-empty
//     string -- also without releasing. That leaves the orphan one write short, and needs a second
//     writer to bring 3 down to 0.
//  3. `FUN_14067a810` -> `FUN_140e71990` -> (`iodev+0x28 != 0`) `FUN_140e728d0` can return 9 after
//     clearing `+0x28` alone, and the wrapper writes `saveState = 0`. Narrower: it needs a deferred
//     file cap parked on the device and its enqueue to fail.
//
// Every other non-1 answer from either poll passes through `FUN_140e72760` first, clearing `+0x10`.
// All three are reachable; which one fired is a fact about a frame.
//
// The witness chains onto both wrappers (so case 3 is visible too), samples the device and
// `saveState` either side of the call, and reports the transitions that leave a save latched with
// nobody polling it, with the caller's RVA (decoded by the table in `save_state_device.rs`). The
// union keeps the product's own detour on `FUN_14067a480` (the menu trace) working.
//
// It forwards every call unchanged. It writes game memory in one place: on the load-poll site,
// `restore_save_state_owner` puts back the 1 the game held one instruction earlier, so the game's
// own pump finishes the save (`save_state_device.rs` explains). The save lane is not restored: its
// only non-releasing answer comes from `FUN_140e728d0`, which clears `iodev+0x28`, so a re-poll
// takes another branch and the leftover is the orphan `drain_orphaned_save_request` releases.

/// `FUN_14067a480`: the load-side poll wrapper. Writes `saveState` 3 or 0 depending on
/// `FUN_140e715e0`'s answer.
const SAVE_STATE_LOAD_POLL_RVA: usize = er_game_base::rva::SL_LOAD_POLL_WRAPPER_RVA;

/// `FUN_14067a810`: the save-side lane wrapper. Writes `saveState = 0` for any
/// `FUN_140e71990` answer that is not 1.
///
/// Its `MOVSS XMM1` just before `call FUN_140e71990` (at `0x14067a819`, same offset on 1.16.2) is
/// a dead store: `FUN_140e71990` touches no XMM register and opens `MOV RBX,RCX; CMP
/// [RCX+0x10],0` on its single integer parameter, so the union's integer shape is correct.
const SAVE_STATE_SAVE_LANE_RVA: usize = er_game_base::rva::SL_SAVE_LANE_WRAPPER_RVA;

/// No abandoning write has been observed.
pub const SAVE_STATE_SITE_NONE: usize = 0;
/// The load-side poll `FUN_14067a480` was the writer.
pub const SAVE_STATE_SITE_LOAD_POLL: usize = 1;
/// The save-side lane `FUN_14067a810` was the writer.
pub const SAVE_STATE_SITE_SAVE_LANE: usize = 2;

/// Does an abandoning write at this site get `saveState` put back?
///
/// Only the load poll:
///
/// * `FUN_14067a480` reaches its `saveState = 0` through `FUN_140e715e0`'s `iodev+0x18 == 0`
///   early-out, which leaves the device byte-identical, so putting the 1 back restores the state
///   of one instruction earlier.
/// * `FUN_14067a810`'s only non-releasing answer comes from `FUN_140e728d0`, which unloads the
///   file cap and zeroes `iodev+0x28` before returning 9; a re-poll takes the `+0x28 == 0` branch,
///   and the leftover is the orphan `drain_orphaned_save_request` releases.
pub fn save_state_site_takes_the_repair(site: usize) -> bool {
    site == SAVE_STATE_SITE_LOAD_POLL
}

/// Name the site that abandoned a save.
pub fn save_state_site_label(site: usize) -> &'static str {
    match site {
        SAVE_STATE_SITE_LOAD_POLL => "load-poll-0x67a480",
        SAVE_STATE_SITE_SAVE_LANE => "save-lane-0x67a810",
        // The three sites from `save_state_writers.rs`, so one table names every site.
        SAVE_STATE_SITE_MENUJOB_LOADWAIT => "menujob-loadwait-0x67a100",
        SAVE_STATE_SITE_SAVE_LANE_ALT => "save-lane-alt-0x67a7b0",
        SAVE_STATE_SITE_SETTER => "setsavestate-0x67bf90",
        _ => "none",
    }
}

/// Did this call take `saveState` off a save the device is still holding?
///
/// * `before_state` must be `SAVE_OWNS`: otherwise this call took no save away.
/// * `after_state` must have left `SAVE_OWNS` (staying at 1 is the common in-flight answer).
/// * the device must still hold the save: a normal completion goes through `FUN_140e72760` and
///   comes back with `save_content` and `job` at zero.
/// * an unreadable sample on either side is never a finding.
pub fn poll_abandoned_a_save(
    before_state: Option<u32>,
    after_state: Option<u32>,
    after: Option<SlRequestSlot>,
) -> bool {
    let (Some(before_state), Some(after_state), Some(after)) = (before_state, after_state, after)
    else {
        return false;
    };
    before_state == GAME_MAN_SAVE_STATE_SAVE_OWNS
        && after_state != GAME_MAN_SAVE_STATE_SAVE_OWNS
        && !after.admits_a_save()
}

/// Calls forwarded through each wrapper, so zero findings can be told from a witness that never
/// installed.
static SAVE_STATE_LOAD_POLL_CALLS: AtomicU64 = AtomicU64::new(0);

/// One bit per distinct value the load poll has returned (value mod 32), so the log carries each
/// branch once instead of once per frame. Answers above 31 fold onto a low bit; the poll's own
/// range is 0..=9, so no real answer collides.
static LOAD_POLL_ANSWERS_SEEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Every distinct answer the load poll has given, low answer first.
///
/// The poll is `FUN_14067a480`: `0` and an already-set error string both mean done, `1` means the
/// read is still in flight, and everything else is an error that also forces `saveState` to `0`.
/// The two this has produced in the wild come straight out of `FUN_140e715e0`, which it wraps:
///
/// | answer | what the game measured |
/// |---|---|
/// | 4 | the save IO object had no device attached -- every poll after a torn-down read answers this |
/// | 5 | the device reported the container could not be read, and the game tore the read down |
///
/// Readable, not only logged, for a caller telling the player why a save did not load.
pub fn load_poll_answers_seen() -> Vec<u32> {
    let seen = LOAD_POLL_ANSWERS_SEEN.load(Ordering::Relaxed);
    (0..32).filter(|bit| seen & (1 << bit) != 0).collect()
}

/// Plain words for one load-poll answer, for a banner rather than a log.
pub fn load_poll_answer_meaning(answer: u32) -> &'static str {
    match answer {
        0 => "the read finished",
        1 => "the read was still running",
        4 => "the game had already closed the save file",
        5 => "the game could not read the save file",
        _ => "the game reported an error reading the save",
    }
}
static SAVE_STATE_SAVE_LANE_CALLS: AtomicU64 = AtomicU64::new(0);
/// Abandoning writes observed. Non-zero means saving died in this run; the fields below say who.
static SAVE_STATE_ABANDONING_WRITES: AtomicU64 = AtomicU64::new(0);
/// `SAVE_STATE_SITE_*` of the first abandoning write (later calls re-observe a latched device).
static SAVE_STATE_FIRST_SITE: AtomicUsize = AtomicUsize::new(SAVE_STATE_SITE_NONE);
/// Game RVA of the code that called the wrapper on that first abandoning write, or 0 when no caller
/// sink was wired.
static SAVE_STATE_FIRST_CALLER_RVA: AtomicUsize = AtomicUsize::new(0);
/// `saveState` immediately after that first abandoning write (0 and 3 are different stories: 3 needs
/// a second writer to finish the orphan, 0 completes it on the spot).
static SAVE_STATE_FIRST_AFTER: AtomicU32 = AtomicU32::new(u32::MAX);
/// The device as it stood after that first abandoning write.
static SAVE_STATE_FIRST_SLOT: SlotSampleCell = SlotSampleCell::new();

/// Where the caller's RVA comes from: a stack walk in the host DLL
/// (`crate::crashlog::trace_first_game_caller_rva`), which knows which module is the game.
pub type CallerRvaFn = fn() -> usize;
static CALLER_RVA_SINK: AtomicUsize = AtomicUsize::new(0);

/// Wire the caller-RVA source. Without it the witness still counts and logs, and says it cannot
/// name the caller.
pub fn set_caller_rva_sink(sink: CallerRvaFn) {
    CALLER_RVA_SINK.store(sink as usize, Ordering::Release);
}

/// The caller's game RVA, or 0 when no sink was wired. Called only on a finding (the walk is
/// expensive).
fn caller_rva() -> usize {
    let raw = CALLER_RVA_SINK.load(Ordering::Acquire);
    if raw == 0 {
        return 0;
    }
    let sink: CallerRvaFn = unsafe { core::mem::transmute::<usize, CallerRvaFn>(raw) };
    sink()
}

#[cfg(windows)]
static ORIG_SAVE_STATE_LOAD_POLL: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static ORIG_SAVE_STATE_SAVE_LANE: AtomicUsize = AtomicUsize::new(0);

/// Forward one wrapper call, sampling either side of it.
///
/// `orig` may be the next chained handler, so it is always called with the four-argument shape.
///
/// # Safety
/// Installed only on the two audited wrappers above, whose parameters are integers.
#[cfg(windows)]
unsafe fn witness_call(
    orig: &'static AtomicUsize,
    site: usize,
    calls: &'static AtomicU64,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    calls.fetch_add(1, Ordering::Relaxed);
    let raw = orig.load(Ordering::SeqCst);
    if raw == 0 {
        // Unreachable (the union publishes `orig` before enabling). 1 is "still in flight" to both
        // wrappers, so neither writes `saveState`.
        return 1;
    }
    let before_state = read_save_state();
    let original: UnionFn = unsafe { core::mem::transmute::<usize, UnionFn>(raw) };
    let answer = unsafe { original(a, b, c, d) };
    // The load poll's answer, logged once per distinct value. `STEP_LoadSaveData_Wait`
    // (0x140af3200) fills ProfileSummary only when this returns 3; 0 advances without filling, 2
    // falls through to state 3 without filling, 4..9 are errors.
    if site == SAVE_STATE_SITE_LOAD_POLL {
        let bit = 1u32 << (answer as u32 & 31);
        if LOAD_POLL_ANSWERS_SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            log_message(format_args!(
                "save-state-witness: load poll 0x67a480 returned {answer} for the FIRST time                  (saveState {before_state:?} -> {after_state_preview:?}); 3 is the only answer that                  fills ProfileSummary in STEP_LoadSaveData_Wait, 0 advances without filling",
                after_state_preview = read_save_state()
            ));
        }
    }
    let after_state = read_save_state();
    // Every witnessed call feeds the whole-set counters in `save_state_writers.rs`.
    note_writer_call(before_state, after_state);
    // The device read (0x38 bytes, every frame) is taken only when `saveState` left `SAVE_OWNS`;
    // otherwise the predicate gets `None`, its unreadable answer.
    let after = (before_state == Some(GAME_MAN_SAVE_STATE_SAVE_OWNS) && after_state != before_state)
        .then(read_sl_slot)
        .flatten();
    if poll_abandoned_a_save(before_state, after_state, after) {
        note_abandoning_write(site, after_state, after, answer);
    }
    answer
}

/// Record and report one abandoning write (cold path).
#[cfg(windows)]
fn note_abandoning_write(
    site: usize,
    after_state: Option<u32>,
    after: Option<SlRequestSlot>,
    answer: usize,
) {
    let total = SAVE_STATE_ABANDONING_WRITES.fetch_add(1, Ordering::SeqCst) + 1;
    let rva = caller_rva();
    // The repair before the log line: the caller runs next on this thread. Load-poll site only.
    let repaired = save_state_site_takes_the_repair(site) && restore_save_state_owner();
    let first = SAVE_STATE_FIRST_SITE
        .compare_exchange(
            SAVE_STATE_SITE_NONE,
            site,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_ok();
    if first {
        SAVE_STATE_FIRST_CALLER_RVA.store(rva, Ordering::SeqCst);
        SAVE_STATE_FIRST_AFTER.store(after_state.unwrap_or(u32::MAX), Ordering::SeqCst);
        store_slot_sample(after, &SAVE_STATE_FIRST_SLOT);
    }
    // Always reported on the first occurrence.
    if should_report(total, first) {
        log_message(format_args!(
            "suppress: SAVE ABANDONED (#{total}) at {} -- the wrapper answered {answer} and left \
             GameMan.saveState at {} while the device still holds the save. Caller game RVA {} \
             (subtract 5 for the call site, then read the decode table in save_state_device.rs). \
             {}. Device after: {}",
            save_state_site_label(site),
            match after_state {
                Some(state) => state.to_string(),
                None => "unreadable".to_owned(),
            },
            match rva {
                0 => "unknown (no caller sink wired by the host DLL)".to_owned(),
                rva => format!("0x{rva:x}"),
            },
            if repaired {
                "saveState PUT BACK to 1, so the game's own pump finishes the save and runs \
                 `FUN_140e72760`"
            } else if save_state_site_takes_the_repair(site) {
                "the repair could NOT be written (GameMan unaddressable), so nothing polls this \
                 save now and every later submit is refused"
            } else {
                "left for `drain_orphaned_save_request`: this site's non-releasing answer already \
                 cleared `iodev+0x28`, so a re-poll takes a different branch"
            },
            describe_slot(after)
        ));
        publish_snapshot();
    }
}

#[cfg(windows)]
unsafe extern "system" fn save_state_load_poll_witness(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    unsafe {
        witness_call(
            &ORIG_SAVE_STATE_LOAD_POLL,
            SAVE_STATE_SITE_LOAD_POLL,
            &SAVE_STATE_LOAD_POLL_CALLS,
            a,
            b,
            c,
            d,
        )
    }
}

#[cfg(windows)]
unsafe extern "system" fn save_state_save_lane_witness(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    unsafe {
        witness_call(
            &ORIG_SAVE_STATE_SAVE_LANE,
            SAVE_STATE_SITE_SAVE_LANE,
            &SAVE_STATE_SAVE_LANE_CALLS,
            a,
            b,
            c,
            d,
        )
    }
}

/// Chain both witnesses onto the wrappers. Never fatal: a failure costs attribution, not saving.
///
/// Registered through [`register_union_hook`], which checks each 2.7.2.0 rva against the detour
/// allowlist and chains with the product's own detour on `FUN_14067a480`.
#[cfg(windows)]
pub fn install_save_state_witness() {
    for (rva, handler, orig, name) in [
        (
            SAVE_STATE_LOAD_POLL_RVA,
            save_state_load_poll_witness as UnionFn,
            &ORIG_SAVE_STATE_LOAD_POLL,
            "load poll 0x67a480",
        ),
        (
            SAVE_STATE_SAVE_LANE_RVA,
            save_state_save_lane_witness as UnionFn,
            &ORIG_SAVE_STATE_SAVE_LANE,
            "save lane 0x67a810",
        ),
    ] {
        // Unresolved (`game_rva_for_hook`, not `game_rva`): `register_union_hook` owns the single
        // build and detour-allowlist check.
        let Ok(address) = er_game_base::mem::game_rva_for_hook(rva as u32) else {
            log_message(format_args!(
                "suppress: save-state witness could not resolve {name}; an abandoned save will stay \
                 unattributed this run"
            ));
            continue;
        };
        match unsafe { register_union_hook(address, handler, orig) } {
            Ok(()) => log_message(format_args!(
                "suppress: save-state witness chained on {name} (0x{address:x}) -- observer only, \
                 forwards every call unchanged"
            )),
            Err(status) => log_message(format_args!(
                "suppress: save-state witness failed on {name}: {status:?}; an abandoned save will \
                 stay unattributed this run"
            )),
        }
    }
}

/// Calls forwarded through the load-side poll wrapper. Zero means the witness never ran.
pub fn save_state_load_poll_calls() -> u64 {
    SAVE_STATE_LOAD_POLL_CALLS.load(Ordering::SeqCst)
}

/// Calls forwarded through the save-side lane wrapper.
pub fn save_state_save_lane_calls() -> u64 {
    SAVE_STATE_SAVE_LANE_CALLS.load(Ordering::SeqCst)
}

/// Writes that left a save latched with nobody polling it. Non-zero means saving died.
pub fn save_state_abandoning_writes() -> u64 {
    SAVE_STATE_ABANDONING_WRITES.load(Ordering::SeqCst)
}

/// Name of the site that did it first.
pub fn save_state_first_site_label() -> &'static str {
    save_state_site_label(SAVE_STATE_FIRST_SITE.load(Ordering::SeqCst))
}

/// Game RVA of the code that called it, or 0 when unattributed.
pub fn save_state_first_caller_rva() -> usize {
    SAVE_STATE_FIRST_CALLER_RVA.load(Ordering::SeqCst)
}

/// `saveState` immediately after the first abandoning write (`u32::MAX` = never observed).
pub fn save_state_first_after() -> u32 {
    SAVE_STATE_FIRST_AFTER.load(Ordering::SeqCst)
}

/// The device as it stood after the first abandoning write.
pub fn save_state_first_slot() -> Option<SlRequestSlot> {
    SAVE_STATE_FIRST_SLOT.snapshot()
}

#[cfg(test)]
mod save_state_witness_tests {
    use super::*;

    fn latched() -> SlRequestSlot {
        SlRequestSlot {
            // The measured 2026-08-31 signature.
            save_content: 0x9ad1_d280,
            job: 0x1_8e31_9ea0,
            ..SlRequestSlot::default()
        }
    }

    /// The finding, and every way of not crying wolf about it.
    #[test]
    fn only_a_write_that_strands_a_held_save_is_a_finding() {
        let clear = SlRequestSlot::default();
        // saveState 1 -> 0 with the save still on the device: the event that ends saving.
        assert!(poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_IDLE),
            Some(latched())
        ));
        // 1 -> 3 needs only one more writer to finish the orphan.
        assert!(poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_LOAD_RESIDENT),
            Some(latched())
        ));
        // A healthy completion: `FUN_140e72760` ran and the device came back empty.
        assert!(!poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_IDLE),
            Some(clear)
        ));
        // Still in flight -- the answer the wrapper gets on almost every frame of a real save.
        assert!(!poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(latched())
        ));
        // No save in flight when the call started (including an already-orphaned device).
        assert!(!poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_IDLE),
            Some(GAME_MAN_SAVE_STATE_IDLE),
            Some(latched())
        ));
        // A load owning the device is not a save being abandoned.
        assert!(!poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_LOAD_OWNS),
            Some(GAME_MAN_SAVE_STATE_LOAD_RESIDENT),
            Some(clear)
        ));
        // Unreadable on either side proves nothing.
        assert!(!poll_abandoned_a_save(
            None,
            Some(GAME_MAN_SAVE_STATE_IDLE),
            Some(latched())
        ));
        assert!(!poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            None,
            Some(latched())
        ));
        assert!(!poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_IDLE),
            None
        ));
    }

    /// The repair is scoped by which native branch it undoes, not by which site is convenient.
    #[test]
    fn only_the_load_poll_site_gets_save_state_put_back() {
        assert!(save_state_site_takes_the_repair(SAVE_STATE_SITE_LOAD_POLL));
        // The save lane's leftovers are the drain's orphan.
        assert!(!save_state_site_takes_the_repair(SAVE_STATE_SITE_SAVE_LANE));
        assert!(!save_state_site_takes_the_repair(SAVE_STATE_SITE_NONE));
    }

    /// The two sites have distinct labels.
    #[test]
    fn every_witness_site_is_distinguishable() {
        let labels: Vec<&str> = [
            SAVE_STATE_SITE_NONE,
            SAVE_STATE_SITE_LOAD_POLL,
            SAVE_STATE_SITE_SAVE_LANE,
        ]
        .into_iter()
        .map(save_state_site_label)
        .collect();
        assert_eq!(labels.len(), 3);
        for (i, label) in labels.iter().enumerate() {
            assert!(!label.is_empty());
            assert!(!labels[..i].contains(label), "duplicate label {label}");
        }
    }

    /// What the witness reports as abandoned is what the orphan drain repairs.
    #[test]
    fn an_abandoned_save_is_the_orphan_the_drain_repairs() {
        let stranded = latched();
        assert!(poll_abandoned_a_save(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_IDLE),
            Some(stranded)
        ));
        assert!(save_request_is_orphaned(
            Some(stranded),
            Some(GAME_MAN_SAVE_STATE_IDLE)
        ));
    }
}
