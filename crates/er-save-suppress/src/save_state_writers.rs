// The rest of the `saveState` writer set: the three writes `save_state_witness.rs` does not see,
// and the counter that says when the answer is "none of them". Same mechanism as that file: a
// union-chained observer that samples `saveState` and the SL device either side of the call,
// forwards every argument and changes no return value.
//
// In the 2026-08-31 wedge, at the instant `saveState` went 1 -> 0 the game's poll `FUN_140e71990`
// answered status 1 on the latched request, and 250 ms later answered 0 and released the device;
// the two witnessed wrappers reported `abandoning_writes = 0` in that run.
//
// The complete writer set, byte-scanned on the 1.16.2 and 2.7.2.0 images and paired
// (`mov [reg+0xb80], imm/reg`, register stores included). Every store in `0x660000..0x6a0000` pairs
// at exactly +0x1300, none added or missing, so 2.7.2.0 has the writers the 1.16.2 decompiles
// describe. Addresses and names are 2.7.2.0:
//
//   store       function                who can reach it                       witnessed
//   0x67925d    FUN_140679240           DoSaveStuff under `IsSaveState7`        no (*)
//   0x67a128    FUN_14067a100           MenuJob step FUN_14082b720              this file
//   0x67a4a2..  FUN_14067a480           load poll (3 and 0)                     witness
//   0x67a7ee    FUN_14067a7b0           MenuJob step FUN_14082b8e0              this file
//   0x67a84b    FUN_14067a810           DoSaveStuff / FUN_14082b8e0             witness
//   0x67bf97    FUN_14067bf90           `SetSaveState(int)` -- see below        this file
//   0x67c38f..  submit builders         each guarded on `saveState == 0`        n/a
//   0x67c425/61 FUN_14067c400           guarded on `saveState == 3`             n/a
//
//   (*) `FUN_140679240` writes `saveState = 0` unconditionally, but `CS::MoveMapStep::DoSaveStuff`
//       reaches it only through `IsSaveState7`, and the wedge forms out of `saveState == 1`, where
//       `DoSaveStuff` takes the `IsSaveState1` arm instead (one `if/else if/else`).
//
// `FUN_14067bf90` is `GameMan::SetSaveState(int)` -- 14 bytes, `MOV RAX,[0x143d709a8];
// MOV [RAX+0xb80],ECX; RET`. It is the only store to the field that writes a register rather than an
// immediate, and its one caller in the whole image is `FUN_140b01000`, the per-frame in-map
// `MoveMapStep` tick, three statements after `DoSaveStuff` and `FUN_140afd060`:
//
//     MOVSS  XMM6,[RDI+0x8]            ; the frame delta
//     call   0x14067b380               ; IsSaveStateIdle()
//     test   AL,AL / JNZ  ...          ; idle -> skip
//     ADDSS  XMM6,[RBX+0x130]          ; accumulate, only while a transaction owns the device
//     COMISS XMM6,[0x142b65a18]        ; == 210.0f
//     MOVSS  [RBX+0x130],XMM6
//     JBE    ...
//     MOV    [RBX+0x130],ESI           ; acc = 0
//     call   0x14067bf90               ; SetSaveState(0)   <-- releases nothing
//
// A watchdog: 210 seconds of continuously non-idle `saveState` forces the field to 0 with the SL
// device untouched, the wedge signature. The accumulator at `MoveMapStep+0x130` is zeroed only
// inside `FUN_140afd060`, which returns early at its own `IsSaveStateIdle` gate, so nothing resets
// it while a transaction is in flight.
//
// It was not the 2026-08-31 writer: that run reached the world at +59230 ms and the wedge was first
// visible at +84123 ms, at most ~25 s against a 210 s threshold.
//
// With these three, the witnessed set covers every store that can take `saveState` off 1.
// `writer_state_exits` counts the witnessed calls that saw `saveState` leave `SAVE_OWNS`, device
// irrelevant. A wedge born with that count at zero and the sites installed was not written by any
// of them; the model (the field, the singleton, our own writers) is what to doubt next.

/// `FUN_14067a100` -- the MenuJob load-save-data wait step's poll wrapper. Calls
/// `FUN_140e71370` on the SL device and writes `saveState = 0` for any answer that is not 1. Its one
/// caller is `FUN_14082b720`, a `MenuJobResult` step (the pipeline in the 2026-08-31 wedge window).
const SAVE_STATE_MENUJOB_LOADWAIT_RVA: usize = 0x67a100;

/// `FUN_14067a7b0` -- the alternate save-wait wrapper. Its one caller `FUN_14082b8e0` picks between
/// it and `FUN_14067a810` on a float at `MenuJob+0x8`:
///
/// ```text
/// if (*(float *)(param_1 + 8) <= 0.0)  FUN_14067a810();  else  FUN_14067a7b0();
/// ```
///
/// Both poll `FUN_140e71990` and both write `saveState = 0` on a non-1 answer; only the second also
/// clears `GameMan+0xbb8` and increments `GameMan+0xbc0`.
const SAVE_STATE_SAVE_LANE_ALT_RVA: usize = 0x67a7b0;

/// `FUN_14067bf90` -- `GameMan::SetSaveState(int)`, the 210-second watchdog's setter (see the
/// header). A 0xe-byte leaf that `.pdata` does not declare.
const SAVE_STATE_SETTER_RVA: usize = 0x67bf90;

/// The MenuJob load-save-data wait step `FUN_14067a100` was the writer.
pub const SAVE_STATE_SITE_MENUJOB_LOADWAIT: usize = 3;
/// The alternate save-wait wrapper `FUN_14067a7b0` was the writer.
pub const SAVE_STATE_SITE_SAVE_LANE_ALT: usize = 4;
/// `GameMan::SetSaveState` was called directly -- on the only caller in the image, the 210-second
/// `MoveMapStep` watchdog.
pub const SAVE_STATE_SITE_SETTER: usize = 5;

/// Calls forwarded through `FUN_14067a100`.
static SAVE_STATE_MENUJOB_LOADWAIT_CALLS: AtomicU64 = AtomicU64::new(0);
/// Calls forwarded through `FUN_14067a7b0`.
static SAVE_STATE_SAVE_LANE_ALT_CALLS: AtomicU64 = AtomicU64::new(0);
/// Calls forwarded through `GameMan::SetSaveState`.
static SAVE_STATE_SETTER_CALLS: AtomicU64 = AtomicU64::new(0);
/// The value the first `SetSaveState` call was asked to write ([`SAVE_STATE_ARG_UNOBSERVED`] until
/// one happens). The watchdog always passes 0, so anything else says the setter has a caller the
/// image scan did not find.
static SAVE_STATE_SETTER_FIRST_ARG: AtomicU32 = AtomicU32::new(SAVE_STATE_ARG_UNOBSERVED);
/// Host-epoch milliseconds of that first `SetSaveState` call, or [`ELAPSED_MS_UNAVAILABLE`].
static SAVE_STATE_SETTER_FIRST_MS: AtomicU64 = AtomicU64::new(ELAPSED_MS_UNAVAILABLE);

/// No `SetSaveState` argument has been observed. `u32::MAX` is not a state the field holds.
pub const SAVE_STATE_ARG_UNOBSERVED: u32 = u32::MAX;

/// Witnessed writer sites that installed.
static SAVE_STATE_WRITER_SITES_INSTALLED: AtomicUsize = AtomicUsize::new(0);
/// Calls forwarded through any witnessed writer site, all five wrappers and the setter.
static SAVE_STATE_WRITER_CALLS: AtomicU64 = AtomicU64::new(0);
/// Witnessed calls that observed `saveState` leave `SAVE_OWNS` across themselves. Blind to the
/// device, unlike [`poll_abandoned_a_save`], and counting healthy completions too, so a zero means
/// no witnessed writer moved the field off 1 at all.
static SAVE_STATE_WRITER_STATE_EXITS: AtomicU64 = AtomicU64::new(0);
/// [`SAVE_STATE_WRITER_CALLS`] as it stood when the wedge was first seen from the dispatch
/// ([`u64::MAX`] = the wedge was never seen).
static SAVE_STATE_WRITER_CALLS_AT_WEDGE: AtomicU64 = AtomicU64::new(u64::MAX);
/// [`SAVE_STATE_WRITER_STATE_EXITS`] at that same moment ([`u64::MAX`] = never seen).
static SAVE_STATE_WRITER_EXITS_AT_WEDGE: AtomicU64 = AtomicU64::new(u64::MAX);

/// Nothing was ever recorded here.
pub const WEDGE_SNAPSHOT_UNRECORDED: u64 = u64::MAX;

/// Record that one witnessed writer site ran, and whether `saveState` left `SAVE_OWNS` across it.
///
/// Called from every witnessed site, including the two in `save_state_witness.rs`.
fn note_writer_call(before_state: Option<u32>, after_state: Option<u32>) {
    SAVE_STATE_WRITER_CALLS.fetch_add(1, Ordering::Relaxed);
    if before_state == Some(GAME_MAN_SAVE_STATE_SAVE_OWNS) && after_state != before_state {
        SAVE_STATE_WRITER_STATE_EXITS.fetch_add(1, Ordering::SeqCst);
    }
}

/// Freeze the writer counters at the first dispatch sample that shows the wedge.
///
/// Called from [`note_wedged_dispatch`] on the first occurrence only, so it describes the birth.
fn snapshot_writers_at_wedge() {
    SAVE_STATE_WRITER_CALLS_AT_WEDGE.store(
        SAVE_STATE_WRITER_CALLS.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    SAVE_STATE_WRITER_EXITS_AT_WEDGE.store(
        SAVE_STATE_WRITER_STATE_EXITS.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
}

/// Did the wedge's `saveState` write come from outside every witnessed site?
///
/// `None` when no site installed or no wedge was seen. `Some(true)`: sites installed, a wedge was
/// born, and no witnessed call had moved `saveState` off `SAVE_OWNS` by then, so the write is none
/// of the six watched stores.
pub fn wedge_writer_is_outside_the_witnessed_set(
    sites_installed: usize,
    exits_at_wedge: u64,
) -> Option<bool> {
    if sites_installed == 0 || exits_at_wedge == WEDGE_SNAPSHOT_UNRECORDED {
        return None;
    }
    Some(exits_at_wedge == 0)
}

/// Calls forwarded through `FUN_14067a100`. Zero with sites installed means the MenuJob load-save-data
/// wait step never ran; zero with none installed means nothing was watching.
pub fn save_state_menujob_loadwait_calls() -> u64 {
    SAVE_STATE_MENUJOB_LOADWAIT_CALLS.load(Ordering::SeqCst)
}

/// Calls forwarded through `FUN_14067a7b0`, the alternate save-wait wrapper.
pub fn save_state_save_lane_alt_calls() -> u64 {
    SAVE_STATE_SAVE_LANE_ALT_CALLS.load(Ordering::SeqCst)
}

/// Calls forwarded through `GameMan::SetSaveState`. Non-zero means the 210-second watchdog fired
/// (its only caller).
pub fn save_state_setter_calls() -> u64 {
    SAVE_STATE_SETTER_CALLS.load(Ordering::SeqCst)
}

/// The value the first `SetSaveState` call wrote ([`SAVE_STATE_ARG_UNOBSERVED`] = never called).
/// The watchdog passes 0; any other value means a caller the image scan did not find.
pub fn save_state_setter_first_arg() -> u32 {
    SAVE_STATE_SETTER_FIRST_ARG.load(Ordering::SeqCst)
}

/// Host-epoch milliseconds of that first `SetSaveState` call ([`ELAPSED_MS_UNAVAILABLE`] = never
/// called, or no clock sink wired -- [`save_state_setter_calls`] tells those apart).
pub fn save_state_setter_first_ms() -> u64 {
    SAVE_STATE_SETTER_FIRST_MS.load(Ordering::SeqCst)
}

/// How many of the six witnessed writer sites installed. Zero means nothing was watching.
pub fn save_state_writer_sites_installed() -> usize {
    SAVE_STATE_WRITER_SITES_INSTALLED.load(Ordering::SeqCst)
}

/// Calls forwarded through any witnessed writer site.
pub fn save_state_writer_calls() -> u64 {
    SAVE_STATE_WRITER_CALLS.load(Ordering::SeqCst)
}

/// Witnessed calls across which `saveState` left `SAVE_OWNS`, device irrelevant.
pub fn save_state_writer_state_exits() -> u64 {
    SAVE_STATE_WRITER_STATE_EXITS.load(Ordering::SeqCst)
}

/// [`save_state_writer_calls`] frozen at the wedge's birth ([`WEDGE_SNAPSHOT_UNRECORDED`] = no wedge).
pub fn save_state_writer_calls_at_wedge() -> u64 {
    SAVE_STATE_WRITER_CALLS_AT_WEDGE.load(Ordering::SeqCst)
}

/// [`save_state_writer_state_exits`] frozen at the wedge's birth ([`WEDGE_SNAPSHOT_UNRECORDED`] = no
/// wedge); see [`wedge_writer_is_outside_the_witnessed_set`].
pub fn save_state_writer_exits_at_wedge() -> u64 {
    SAVE_STATE_WRITER_EXITS_AT_WEDGE.load(Ordering::SeqCst)
}

/// The one-sentence reading of the pair above.
pub fn wedge_writer_verdict() -> &'static str {
    match wedge_writer_is_outside_the_witnessed_set(
        save_state_writer_sites_installed(),
        save_state_writer_exits_at_wedge(),
    ) {
        None if save_state_writer_sites_installed() == 0 =>
            "no writer site installed -- every counter here is silent for that reason, not because \
             nothing happened",
        None => "no wedge was seen from the dispatch this run, so there is nothing to attribute",
        Some(true) =>
            "the wedge formed with ZERO witnessed writes taking saveState off 1 -- the write did not \
             come through any store this crate watches, and the model is what to doubt next",
        Some(false) =>
            "a witnessed writer did take saveState off 1 before the wedge; read \
             oracle_save_state_first_site and _first_caller_rva for which",
    }
}

#[cfg(windows)]
static ORIG_SAVE_STATE_MENUJOB_LOADWAIT: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static ORIG_SAVE_STATE_SAVE_LANE_ALT: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static ORIG_SAVE_STATE_SETTER: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
unsafe extern "system" fn save_state_menujob_loadwait_witness(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    unsafe {
        witness_call(
            &ORIG_SAVE_STATE_MENUJOB_LOADWAIT,
            SAVE_STATE_SITE_MENUJOB_LOADWAIT,
            &SAVE_STATE_MENUJOB_LOADWAIT_CALLS,
            a,
            b,
            c,
            d,
        )
    }
}

#[cfg(windows)]
unsafe extern "system" fn save_state_save_lane_alt_witness(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    unsafe {
        witness_call(
            &ORIG_SAVE_STATE_SAVE_LANE_ALT,
            SAVE_STATE_SITE_SAVE_LANE_ALT,
            &SAVE_STATE_SAVE_LANE_ALT_CALLS,
            a,
            b,
            c,
            d,
        )
    }
}

/// Forward `GameMan::SetSaveState(int)`, recording the value it was asked to write.
///
/// Not `witness_call`, which is for poll wrappers: this is the write itself, so the argument in
/// `ECX` is the finding. Otherwise the same shape: forward unchanged, sample either side.
///
/// # Safety
/// Installed only on the audited `SAVE_STATE_SETTER_RVA`, whose single parameter is an integer.
#[cfg(windows)]
unsafe extern "system" fn save_state_setter_witness(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let calls = SAVE_STATE_SETTER_CALLS.fetch_add(1, Ordering::SeqCst) + 1;
    let raw = ORIG_SAVE_STATE_SETTER.load(Ordering::SeqCst);
    if raw == 0 {
        // Unreachable: the union publishes `orig` before enabling the detour.
        log_message(format_args!(
            "suppress: BUG -- SetSaveState witness ran with no trampoline; the game's write to \
             GameMan.saveState was DROPPED (call #{calls}, value {a})"
        ));
        return 0;
    }
    let before_state = read_save_state();
    let original: UnionFn = unsafe { core::mem::transmute::<usize, UnionFn>(raw) };
    let answer = unsafe { original(a, b, c, d) };
    let after_state = read_save_state();
    note_writer_call(before_state, after_state);
    let requested = (a & 0xffff_ffff) as u32;
    let stamp = elapsed_ms();
    if SAVE_STATE_SETTER_FIRST_ARG
        .compare_exchange(
            SAVE_STATE_ARG_UNOBSERVED,
            requested,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_ok()
    {
        SAVE_STATE_SETTER_FIRST_MS.store(stamp, Ordering::SeqCst);
        // Always logged on the first call: the watchdog firing.
        log_message(format_args!(
            "suppress: GameMan::SetSaveState({requested}) CALLED (#{calls}) -- the only caller in \
             the image is the MoveMapStep 210-second watchdog at FUN_140b01000, which forces \
             saveState without touching the SL device. saveState {} -> {}. Stamp: {}. Device: {}",
            match before_state {
                Some(state) => state.to_string(),
                None => "unreadable".to_owned(),
            },
            match after_state {
                Some(state) => state.to_string(),
                None => "unreadable".to_owned(),
            },
            match stamp {
                ELAPSED_MS_UNAVAILABLE => "unstamped (no clock sink wired)".to_owned(),
                ms => format!("+{ms}ms"),
            },
            describe_slot(read_sl_slot())
        ));
        publish_snapshot();
    }
    // The device is read only when `saveState` left `SAVE_OWNS`, as in `witness_call`.
    let after = (before_state == Some(GAME_MAN_SAVE_STATE_SAVE_OWNS) && after_state != before_state)
        .then(read_sl_slot)
        .flatten();
    if poll_abandoned_a_save(before_state, after_state, after) {
        note_abandoning_write(SAVE_STATE_SITE_SETTER, after_state, after, answer);
    }
    answer
}

/// Chain the three remaining writer observers. Never fatal: a failure costs attribution, not saving.
///
/// Registered through [`register_union_hook`], like `install_save_state_witness`.
#[cfg(windows)]
pub fn install_save_state_writers() {
    for (rva, handler, orig, name) in [
        (
            SAVE_STATE_MENUJOB_LOADWAIT_RVA,
            save_state_menujob_loadwait_witness as UnionFn,
            &ORIG_SAVE_STATE_MENUJOB_LOADWAIT,
            "menujob load-save-data wait 0x67a100",
        ),
        (
            SAVE_STATE_SAVE_LANE_ALT_RVA,
            save_state_save_lane_alt_witness as UnionFn,
            &ORIG_SAVE_STATE_SAVE_LANE_ALT,
            "alternate save-wait 0x67a7b0",
        ),
        (
            SAVE_STATE_SETTER_RVA,
            save_state_setter_witness as UnionFn,
            &ORIG_SAVE_STATE_SETTER,
            "GameMan::SetSaveState 0x67bf90",
        ),
    ] {
        // Unresolved (`game_rva_for_hook`): `register_union_hook` owns the single resolve.
        let Ok(address) = er_game_base::mem::game_rva_for_hook(rva as u32) else {
            log_message(format_args!(
                "suppress: save-state writer witness could not resolve {name}; a saveState write \
                 from that site will stay unattributed this run"
            ));
            continue;
        };
        match unsafe { register_union_hook(address, handler, orig) } {
            Ok(()) => {
                SAVE_STATE_WRITER_SITES_INSTALLED.fetch_add(1, Ordering::SeqCst);
                log_message(format_args!(
                    "suppress: save-state writer witness chained on {name} (0x{address:x}) -- \
                     observer only, forwards every call unchanged"
                ));
            }
            Err(status) => log_message(format_args!(
                "suppress: save-state writer witness failed on {name}: {status:?}; a saveState \
                 write from that site will stay unattributed this run"
            )),
        }
    }
}

#[cfg(test)]
mod save_state_writers_tests {
    use super::*;

    /// The decisive negative, and the two ways of refusing to draw it.
    #[test]
    fn a_wedge_with_no_witnessed_state_exit_indicts_the_model_not_a_site() {
        // Sites installed, a wedge recorded, and no witnessed call moved `saveState` off 1.
        assert_eq!(
            wedge_writer_is_outside_the_witnessed_set(6, 0),
            Some(true)
        );
        // A witnessed writer did move it.
        assert_eq!(
            wedge_writer_is_outside_the_witnessed_set(6, 3),
            Some(false)
        );
        // Nothing installed.
        assert_eq!(wedge_writer_is_outside_the_witnessed_set(0, 0), None);
        // No wedge seen.
        assert_eq!(
            wedge_writer_is_outside_the_witnessed_set(6, WEDGE_SNAPSHOT_UNRECORDED),
            None
        );
        // ...not even when some sites installed and some did not.
        assert_eq!(
            wedge_writer_is_outside_the_witnessed_set(2, WEDGE_SNAPSHOT_UNRECORDED),
            None
        );
    }

    /// Every field this file adds reads as absent before anything runs, never as a measured zero.
    #[test]
    fn an_unobserved_writer_set_reads_as_absent_not_as_zero() {
        assert_eq!(save_state_writer_sites_installed(), 0);
        assert_eq!(save_state_setter_first_arg(), SAVE_STATE_ARG_UNOBSERVED);
        assert_eq!(save_state_setter_first_ms(), ELAPSED_MS_UNAVAILABLE);
        assert_eq!(save_state_writer_calls_at_wedge(), WEDGE_SNAPSHOT_UNRECORDED);
        assert_eq!(save_state_writer_exits_at_wedge(), WEDGE_SNAPSHOT_UNRECORDED);
        // The sentinel is not a value the field can hold.
        assert_ne!(SAVE_STATE_ARG_UNOBSERVED, GAME_MAN_SAVE_STATE_IDLE);
        assert_ne!(SAVE_STATE_ARG_UNOBSERVED, GAME_MAN_SAVE_STATE_SAVE_OWNS);
        assert_ne!(SAVE_STATE_ARG_UNOBSERVED, GAME_MAN_SAVE_STATE_LOAD_OWNS);
        assert_ne!(SAVE_STATE_ARG_UNOBSERVED, GAME_MAN_SAVE_STATE_LOAD_RESIDENT);
        // Silent for lack of an instrument, not a clean run.
        assert!(wedge_writer_verdict().contains("no writer site installed"));
    }

    /// `note_writer_call` counts an exit from `SAVE_OWNS` and nothing else.
    #[test]
    fn only_leaving_save_owns_counts_as_a_writer_state_exit() {
        let before = save_state_writer_state_exits();
        // Still in flight: the answer on almost every frame of a real save.
        note_writer_call(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
        );
        // The save side was not even involved.
        note_writer_call(
            Some(GAME_MAN_SAVE_STATE_LOAD_OWNS),
            Some(GAME_MAN_SAVE_STATE_IDLE),
        );
        // Unknown on either side is never evidence.
        note_writer_call(None, Some(GAME_MAN_SAVE_STATE_IDLE));
        note_writer_call(Some(GAME_MAN_SAVE_STATE_SAVE_OWNS), None);
        assert_eq!(save_state_writer_state_exits(), before + 1);
        // The last one above was an exit: 1 -> unreadable still leaves `SAVE_OWNS`.
        note_writer_call(
            Some(GAME_MAN_SAVE_STATE_SAVE_OWNS),
            Some(GAME_MAN_SAVE_STATE_IDLE),
        );
        assert_eq!(save_state_writer_state_exits(), before + 2);
        assert!(save_state_writer_calls() >= 5);
    }

    /// Every writer site has its own label.
    #[test]
    fn every_writer_site_has_its_own_label() {
        let labels: Vec<&str> = [
            SAVE_STATE_SITE_NONE,
            SAVE_STATE_SITE_LOAD_POLL,
            SAVE_STATE_SITE_SAVE_LANE,
            SAVE_STATE_SITE_MENUJOB_LOADWAIT,
            SAVE_STATE_SITE_SAVE_LANE_ALT,
            SAVE_STATE_SITE_SETTER,
        ]
        .into_iter()
        .map(save_state_site_label)
        .collect();
        for (i, label) in labels.iter().enumerate() {
            // Index 0 is the unknown site, "none".
            if i > 0 {
                assert_ne!(*label, "none", "site {i} fell through to the unknown label");
            }
            assert!(!labels[..i].contains(label), "duplicate label {label}");
        }
    }

    /// None of these three sites writes the field; only the load poll repairs.
    #[test]
    fn no_new_writer_site_touches_game_memory() {
        assert!(!save_state_site_takes_the_repair(
            SAVE_STATE_SITE_MENUJOB_LOADWAIT
        ));
        assert!(!save_state_site_takes_the_repair(
            SAVE_STATE_SITE_SAVE_LANE_ALT
        ));
        assert!(!save_state_site_takes_the_repair(SAVE_STATE_SITE_SETTER));
    }
}
