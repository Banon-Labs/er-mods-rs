// The birth of the wedge, timestamped, and the host clock that lines the stamp up with the rest of
// a run's evidence. This names the first frame the wedge is visible from the dispatch, the vantage
// point that keeps working once the `saveState` wrappers stop being called.

/// Signature of the clock sink: milliseconds since the host's own log epoch, the one every
/// `[+<n>ms]` prefix in `er-quickload-autoload-debug.log` and every record in
/// `er-quickload-continue-trace.log` counts from, so a stamp lines up with the accept record that
/// latched the device.
pub type ClockSinkFn = fn() -> u64;
static CLOCK_SINK: AtomicUsize = AtomicUsize::new(0);

/// Install the clock sink. Call once, before [`install`]/[`install_observers_only`]. Optional:
/// without it every stamp reads [`ELAPSED_MS_UNAVAILABLE`] ("unstamped").
pub fn set_clock_sink(sink: ClockSinkFn) {
    CLOCK_SINK.store(sink as usize, Ordering::Release);
}

/// Sentinel for a stamp taken with no clock sink wired -- Not a moment in time.
pub const ELAPSED_MS_UNAVAILABLE: u64 = u64::MAX;

/// Milliseconds since the host's log epoch, or [`ELAPSED_MS_UNAVAILABLE`] when no sink is wired.
fn elapsed_ms() -> u64 {
    let raw = CLOCK_SINK.load(Ordering::Acquire);
    if raw == 0 {
        return ELAPSED_MS_UNAVAILABLE;
    }
    // SAFETY: `raw` is only ever a `ClockSinkFn` stored by `set_clock_sink`.
    let sink: ClockSinkFn = unsafe { std::mem::transmute::<usize, ClockSinkFn>(raw) };
    sink()
}

// The birth of the wedge. `DECLINE_SLOT` / `DECLINE_SAVE_STATE` in `lib.rs` are last-writer-wins:
// on the 2026-08-31 run the published sample came from decline 8,638 of 8,638, four minutes after
// the state formed and byte-identical to the 8,637 before it. These are first-writer-wins over the
// condition that defines the wedge. The captured `+0x10` matched against the accept records in
// `er-quickload-continue-trace.log` (which log the `SLSaveContent` each accepting lane built) names
// the submit still on the device. Same `observe_dispatch` sample; no new hook.

/// Declines whose sample showed a save latched on a device the game thinks is idle. Beside
/// `DISPATCH_DECLINES`: nearly equal means the wedge lasted the whole run; small means the device
/// latched briefly and recovered.
static DISPATCH_LATCHED_DECLINES: AtomicU64 = AtomicU64::new(0);
/// 0 until the first wedged sample is recorded ("never seen" vs "seen, all zero").
static DISPATCH_FIRST_LATCHED_SEEN: AtomicUsize = AtomicUsize::new(0);
/// The device as it stood at that first wedged sample -- `+0x10` and `+0x20` are the two the
/// builders' precondition tests, and the two that identify the submit.
static DISPATCH_FIRST_LATCHED_SLOT: SlotSampleCell = SlotSampleCell::new();
/// Host-epoch milliseconds at that first wedged sample ([`ELAPSED_MS_UNAVAILABLE`] = unstamped).
static DISPATCH_FIRST_LATCHED_MS: AtomicU64 = AtomicU64::new(ELAPSED_MS_UNAVAILABLE);
/// Which dispatch entry it was (1-based, counting all lanes).
static DISPATCH_FIRST_LATCHED_CALL: AtomicU64 = AtomicU64::new(0);
/// `SAVE_LANE_*` of that first wedged sample.
static DISPATCH_FIRST_LATCHED_LANE: AtomicUsize = AtomicUsize::new(SAVE_LANE_NONE);

/// Does this dispatch sample show a save the game has stopped believing in?
///
/// `iodev+0x10 != 0` with `saveState == 0`: the device holds save content and the mutex is free.
/// Every submit path sets `saveState = 1` at its commit tail and only `FUN_140e72760` clears
/// `+0x10`, so the pair cannot occur in a healthy transaction.
///
/// Looser than [`save_request_is_orphaned`], which gates a call into the engine and so also
/// demands `load_content == 0` and `file_cap == 0`; this one gates a counter and must see the
/// compound states. An unreadable device or `GameMan` is never a finding.
pub fn dispatch_sample_is_wedged(slot: Option<SlRequestSlot>, save_state: Option<u32>) -> bool {
    let (Some(slot), Some(save_state)) = (slot, save_state) else {
        return false;
    };
    slot.save_content != 0 && save_state == GAME_MAN_SAVE_STATE_IDLE
}

/// Dispatch declines whose sample matched [`dispatch_sample_is_wedged`].
///
/// Read it against [`dispatch_declines`]: zero with declines recorded rules the wedge out as their
/// cause.
pub fn dispatch_latched_declines() -> u64 {
    DISPATCH_LATCHED_DECLINES.load(Ordering::SeqCst)
}

/// The device at the first wedged dispatch sample, or `None` when none was ever seen.
///
/// `save_content` (`iodev+0x10`) is the `SLSaveContent` of the submit that is still on the device.
/// Compare it against the accept records to name which submit wedged; `job` (`iodev+0x20`) says
/// whether that submit reached `FUN_140e730b0` (non-zero) or was deferred/never enqueued (zero).
pub fn dispatch_first_latched_slot() -> Option<SlRequestSlot> {
    (DISPATCH_FIRST_LATCHED_SEEN.load(Ordering::SeqCst) != 0)
        .then(|| DISPATCH_FIRST_LATCHED_SLOT.snapshot())
        .flatten()
}

/// Host-epoch milliseconds at that first wedged sample, or [`ELAPSED_MS_UNAVAILABLE`] when it was
/// never seen or no clock sink was wired. Read [`dispatch_first_latched_slot`] to tell those apart.
pub fn dispatch_first_latched_ms() -> u64 {
    DISPATCH_FIRST_LATCHED_MS.load(Ordering::SeqCst)
}

/// Dispatch entry number (1-based, all lanes) of that first wedged sample; 0 = never seen.
pub fn dispatch_first_latched_call() -> u64 {
    DISPATCH_FIRST_LATCHED_CALL.load(Ordering::SeqCst)
}

/// `SAVE_LANE_*` of that first wedged sample.
pub fn dispatch_first_latched_lane() -> usize {
    DISPATCH_FIRST_LATCHED_LANE.load(Ordering::SeqCst)
}

/// Record one wedged dispatch sample, latching the first one.
///
/// Cold path. The log line is emitted on the first occurrence alone: the state is a fixpoint.
#[cfg(windows)]
fn note_wedged_dispatch(slot: Option<SlRequestSlot>, lane: usize, call: u64) {
    let total = DISPATCH_LATCHED_DECLINES.fetch_add(1, Ordering::SeqCst) + 1;
    if DISPATCH_FIRST_LATCHED_SEEN.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    let stamp = elapsed_ms();
    // Freeze the writer counters at the same first occurrence (at zero exits, a verdict on the
    // whole writer set).
    snapshot_writers_at_wedge();
    // Attribute the content to the submit that latched it (`save_submit_latch.rs`).
    if let Some(sample) = slot {
        snapshot_latch_at_wedge(sample.save_content);
    }
    store_slot_sample(slot, &DISPATCH_FIRST_LATCHED_SLOT);
    DISPATCH_FIRST_LATCHED_MS.store(stamp, Ordering::SeqCst);
    DISPATCH_FIRST_LATCHED_CALL.store(call, Ordering::SeqCst);
    DISPATCH_FIRST_LATCHED_LANE.store(lane, Ordering::SeqCst);
    log_message(format_args!(
        "suppress: WEDGE BORN (#{total}) at dispatch entry {call}, lane {lane} -- the SL device \
         holds a save (iodev+0x10 != 0) while GameMan.saveState is 0, so nothing will poll it and \
         every later submit fails `iodev+0x10 == 0 && iodev+0x20 == 0`. Stamp: {}. Device: {}",
        match stamp {
            ELAPSED_MS_UNAVAILABLE => "unstamped (no clock sink wired)".to_owned(),
            ms => format!("+{ms}ms"),
        },
        describe_slot(slot)
    ));
    publish_snapshot();
}

#[cfg(test)]
mod save_wedge_birth_tests {
    use super::*;

    /// What counts as the birth of the wedge, and what does not.
    #[test]
    fn only_a_save_the_game_stopped_believing_in_is_a_wedge() {
        let clear = SlRequestSlot::default();
        let latched = SlRequestSlot {
            // The measured 2026-08-31 signature.
            save_content: 0x9ad1_d280,
            job: 0x1_8e31_9ea0,
            ..clear
        };

        // Content on the device, mutex free.
        assert!(dispatch_sample_is_wedged(
            Some(latched),
            Some(GAME_MAN_SAVE_STATE_IDLE)
        ));
        // An ordinary in-flight save, polled every frame under IsSaveState1.
        assert!(!dispatch_sample_is_wedged(
            Some(latched),
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS)
        ));
        // Load phases own the transaction too; a save cannot even submit at 2.
        assert!(!dispatch_sample_is_wedged(
            Some(latched),
            Some(GAME_MAN_SAVE_STATE_LOAD_OWNS)
        ));
        assert!(!dispatch_sample_is_wedged(
            Some(latched),
            Some(GAME_MAN_SAVE_STATE_LOAD_RESIDENT)
        ));
        // Idle device and mutex: the resting state.
        assert!(!dispatch_sample_is_wedged(
            Some(clear),
            Some(GAME_MAN_SAVE_STATE_IDLE)
        ));
        // Unknown is never evidence, on either side.
        assert!(!dispatch_sample_is_wedged(None, Some(GAME_MAN_SAVE_STATE_IDLE)));
        assert!(!dispatch_sample_is_wedged(Some(latched), None));

        // Looser than the drain's predicate: compound states still count here.
        let compound = SlRequestSlot {
            load_content: 0xdead,
            file_cap: 0xbeef,
            ..latched
        };
        assert!(dispatch_sample_is_wedged(
            Some(compound),
            Some(GAME_MAN_SAVE_STATE_IDLE)
        ));
        assert!(!save_request_is_orphaned(
            Some(compound),
            Some(GAME_MAN_SAVE_STATE_IDLE)
        ));
        // Wherever the drain acts, the observer reports first.
        assert!(save_request_is_orphaned(
            Some(latched),
            Some(GAME_MAN_SAVE_STATE_IDLE)
        ));
        assert!(dispatch_sample_is_wedged(
            Some(latched),
            Some(GAME_MAN_SAVE_STATE_IDLE)
        ));
    }

    /// "Never seen" reads as absent, not as a measured zero.
    #[test]
    fn an_unobserved_first_latched_sample_reads_as_absent_not_as_zero() {
        assert_eq!(dispatch_first_latched_slot(), None);
        assert_eq!(dispatch_first_latched_call(), 0);
        assert_eq!(dispatch_first_latched_ms(), ELAPSED_MS_UNAVAILABLE);
        assert_eq!(dispatch_first_latched_lane(), SAVE_LANE_NONE);
        assert_eq!(dispatch_latched_declines(), 0);
    }

    /// With no clock sink wired the stamp is the sentinel.
    #[test]
    fn an_unwired_clock_reports_the_sentinel_rather_than_a_time() {
        assert_eq!(elapsed_ms(), ELAPSED_MS_UNAVAILABLE);
    }
}
