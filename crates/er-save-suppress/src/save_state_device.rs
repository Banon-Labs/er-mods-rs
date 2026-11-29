// The `saveState` field: reading it, and putting back the one write that kills a save.
// `save_orphan_drain.rs` repairs the dead state after the fact; `save_state_witness.rs` names the
// frame that creates it; this file owns the field and the write that stops the state forming.
//
// (1.16.2 decompile; the 2.7.2.0 bodies at `0x14067a480` / `0x140e715e0` are the same code.)
//
// `FUN_140e715e0`, the load-side status call, opens
//
//     if (iodev+0x18 == 0 || iodev+0x20 == 0) return 4;
//
// `+0x18` is the load's payload pointer, 0 for the entire life of a save, and the wrapper
// `FUN_14067a480` writes `saveState = 0` for any answer but 0 or 1. One call while a save owns the
// device takes the mutex off the save having released nothing, and `FUN_140e724c0`'s `iodev+0x10
// == 0 && iodev+0x20 == 0` refuses every later submit for the rest of the process. That is the
// shape of the 2026-08-31 wedge (8629 of 8638 dispatches declined).
//
// `CS::MoveMapStep::DoSaveStuff` enters the wrapper only under `GameMan::IsSaveState2()`. Four
// other callers have no such guard. Ghidra's xref set for the wrapper is exactly these five on both
// images (a sixth reference is a `.pdata` unwind record), and an `E8` scan of the 2.7.2.0 image
// finds the same five:
//
//   2.7.2.0 call  containing function                       guarded on `saveState`?
//   0x82bc27      MenuJob step, 0x60000 buffer,             no
//                 `GameSettings::LoadDefault` -- game settings
//   0x82bfe6      MenuJob step, 0x240010 buffer,            no
//                 system data
//   0x82d726      MenuJob step, 0x280000 buffer,            no
//                 `SetSaveSlot` + `ProfileSummary` -- character slot
//   0xaf3216      `CS::MoveMapListStep::STEP_LoadSaveData_Wait`  no
//   0xafd40b      `CS::MoveMapStep::DoSaveStuff`            yes (`IsSaveState2`)
//
// The call offset inside each function is the same on 1.16.2 and 2.7.2.0 (0x37, 0x26, 0x46, 0x16,
// 0x15b). `oracle_save_state_first_caller_rva` is the return address: subtract 5 and read the row.
//
// In vanilla the four unguarded callers run only while their own load owns the device
// (`saveState == 2`), when a save cannot submit. The product's reload submits and consumes the
// save-data read itself before `continue_confirm`, so the native world-load transition can reach a
// poll with `saveState` back at 0, long enough for an autosave to take the device.
//
// The 2026-08-31 wedge did not come through this door: that run hooked `FUN_14067a480` from boot
// (`b80_poll` in `er-quickload-continue-trace.log`, unthrottled) and recorded seven calls, the last
// the product's own reload drain, before the autosave that latched. The repair below is inert
// where it does not apply.
//
// The repair puts `saveState` back to 1 (the game's value one instruction earlier) when a poll
// left it elsewhere with the save still on the device. The wrapper's return value is unchanged,
// nothing is polled, enqueued or released, and the game's own pump (`DoSaveStuff` under
// `IsSaveState1` -> `FUN_14067a810` -> `FUN_140e71990`) finishes the save. If no pump arrives, the
// result is `saveState == 1` with a save on the device: an ordinary in-flight save that keeps
// `FUN_14067cc40`'s `saveState == 0` guard closed and recovers when any pump runs.

/// Read `GameMan+0xb80` (`saveState`), or `None` when it is not reachable.
#[cfg(windows)]
fn read_save_state() -> Option<u32> {
    let ptr = save_state_ptr()?;
    // SAFETY: `save_state_ptr` returned it, so the address was proven readable by the same
    // `safe_read_usize` that resolved the singleton.
    unsafe { er_game_base::mem::safe_read_usize(ptr as usize) }.map(|raw| (raw & 0xffff_ffff) as u32)
}

/// `GameMan+0xb80` as a pointer, or `None` when `GameMan` is not resolvable yet. `Some` means a
/// live `GameMan` (read through `safe_read_usize`) and a mapped field.
#[cfg(windows)]
fn save_state_ptr() -> Option<*mut u32> {
    use er_game_base::{mem::safe_read_usize, rva::GAME_MAN_SINGLETON_RVA};

    /// `GameMan::saveState`. `CS::GameMan::GameMan` (2.7.2.0 0x1406771a0) writes
    /// `mov %r14d,0xb80(%rsi)` at 0x14067746f; its 1.16.2 and 1.17 bodies align 1296/1296
    /// instructions with 142 field offsets and zero moved. Frozen in
    /// `scripts/check-object-field-offsets.py`.
    ///
    /// The name comes from the game: `IsSaveState1` (0x14067b310) and `IsSaveState2`
    /// (0x14067b2f0) are leaves that load the GameMan singleton and `cmp dword ptr
    /// [rax+0xb80],N`. A scan of all 37 accesses across the 288 GameMan-referencing functions
    /// shows both lanes stamp it: save/preview 1, load 2, resident 3.
    const GAME_MAN_SAVE_STATE_B80_OFFSET: usize = 0xb80;

    let base = er_game_base::mem::game_module_base().ok()?;
    let game_man = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GAME_MAN_SINGLETON_RVA,
            "GAME_MAN_SINGLETON_RVA",
        ))
    }?;
    if game_man < 0x10000 {
        return None;
    }
    // Prove the field itself is mapped before handing out a pointer that will be written.
    unsafe { safe_read_usize(game_man + GAME_MAN_SAVE_STATE_B80_OFFSET) }?;
    Some((game_man + GAME_MAN_SAVE_STATE_B80_OFFSET) as *mut u32)
}

/// Times the load poll's `saveState = 0` was put back to 1 over a save the device still held: the
/// wedge happened and was intercepted (`oracle_save_state_abandoning_writes` counts the write).
static SAVE_STATE_OWNER_RESTORES: AtomicU64 = AtomicU64::new(0);
/// Times the repair was wanted but `GameMan` could not be addressed: a wedge went through
/// unrepaired.
static SAVE_STATE_OWNER_RESTORE_FAILURES: AtomicU64 = AtomicU64::new(0);

/// Put `saveState` back to `SAVE_OWNS` after a poll took it off a save the device still holds.
/// Returns whether the write landed. The caller has established the precondition through
/// [`poll_abandoned_a_save`].
#[cfg(windows)]
fn restore_save_state_owner() -> bool {
    let Some(ptr) = save_state_ptr() else {
        SAVE_STATE_OWNER_RESTORE_FAILURES.fetch_add(1, Ordering::SeqCst);
        return false;
    };
    // SAFETY: `save_state_ptr` proved `GameMan` resolves and the field is mapped. The write is a
    // single aligned dword to the field the game writes from this same thread (every caller of the
    // wrapper is a game-thread step or MenuJob body), so it cannot tear against a concurrent
    // native write.
    unsafe { ptr.write(GAME_MAN_SAVE_STATE_SAVE_OWNS) };
    SAVE_STATE_OWNER_RESTORES.fetch_add(1, Ordering::SeqCst);
    true
}

/// Repairs performed. Non-zero means a save would have been stranded and was not.
pub fn save_state_owner_restores() -> u64 {
    SAVE_STATE_OWNER_RESTORES.load(Ordering::SeqCst)
}

/// Repairs that could not be performed because `GameMan` was unaddressable. Non-zero means a save
/// was stranded despite the repair being wired.
pub fn save_state_owner_restore_failures() -> u64 {
    SAVE_STATE_OWNER_RESTORE_FAILURES.load(Ordering::SeqCst)
}

/// Did the lane refuse before it reached the submit builder?
///
/// `FUN_14067cc40` opens `if (GameMan->saveState != 0) return 0;`, never calling `FUN_140e724c0`,
/// so the device fields are bystanders to that refusal (`classify_sl_bail` reads only the device).
/// An unreadable `saveState` is never reported as the mutex.
pub fn dispatch_refusal_is_the_mutex(save_state: Option<u32>) -> bool {
    matches!(save_state, Some(state) if state != GAME_MAN_SAVE_STATE_IDLE)
}

/// `GameMan.saveState` at the most recent dispatch decline (`u32::MAX` = unsampled/unreadable).
static DECLINE_SAVE_STATE: AtomicU32 = AtomicU32::new(u32::MAX);
/// `GameMan.saveState` at the most recent dispatch decline (`u32::MAX` = unsampled). Non-idle means
/// the lane never reached the submit builder, so [`decline_bail_reason`] describes a bystander.
pub fn decline_save_state() -> u32 {
    DECLINE_SAVE_STATE.load(Ordering::SeqCst)
}

#[cfg(test)]
mod save_state_device_tests {
    use super::*;

    /// A latched-looking device is only evidence when the lane reached the builder.
    #[test]
    fn a_non_idle_save_state_means_the_builder_was_never_reached() {
        // The wedge: the mutex is free, so the device fields refused the save.
        assert!(!dispatch_refusal_is_the_mutex(Some(
            GAME_MAN_SAVE_STATE_IDLE
        )));
        // An ordinary in-flight save: the lane returned at its first line.
        assert!(dispatch_refusal_is_the_mutex(Some(
            GAME_MAN_SAVE_STATE_SAVE_OWNS
        )));
        // A load owns the device: also a refusal at the first line, for a different reason.
        assert!(dispatch_refusal_is_the_mutex(Some(
            GAME_MAN_SAVE_STATE_LOAD_OWNS
        )));
        assert!(dispatch_refusal_is_the_mutex(Some(
            GAME_MAN_SAVE_STATE_LOAD_RESIDENT
        )));
        // Unknown is never evidence, in either direction.
        assert!(!dispatch_refusal_is_the_mutex(None));
    }
}
