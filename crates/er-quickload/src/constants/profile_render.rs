// ============================================================================================
// Ownership ledger: every "take" (we become responsible for freeing a native object, e.g. a
// CSMenuProfModelRend excluded from the engine's delete) and "release" (handed back to the native
// lifecycle) is counted per class, and a per-switch check asserts outstanding <= bound, so a
// one-sided release shows as outstanding climbing per switch.
// ============================================================================================
/// Classes of native object we take manual ownership of. Only classes with a release obligation
/// belong here (borrowed engine pointers such as the RT/depth pins are not ownership).
#[derive(Clone, Copy)]
pub(crate) enum OwnedClass {
    /// The teardown-spared portrait renderer (excluded from the native delete; we must delete it).
    SparedRenderer = 0,
}
pub(crate) const OWNED_CLASS_COUNT: usize = 1;
pub(crate) static OWNED_TAKEN: [AtomicUsize; OWNED_CLASS_COUNT] =
    [const { AtomicUsize::new(0) }; OWNED_CLASS_COUNT];
pub(crate) static OWNED_RELEASED: [AtomicUsize; OWNED_CLASS_COUNT] =
    [const { AtomicUsize::new(0) }; OWNED_CLASS_COUNT];
/// Per-class high-water of outstanding (should equal the bound in a healthy run, exceed it on a leak).
pub(crate) static OWNED_MAX_OUTSTANDING: [AtomicUsize; OWNED_CLASS_COUNT] =
    [const { AtomicUsize::new(0) }; OWNED_CLASS_COUNT];
/// Gate-local `CS::MenuWindowJob::Run` hook state. `MENU_WINDOW_JOB_RUN_RVA` is defined with the
/// title-cover constants above; System Quit reuses that same live/deobf target.
#[allow(dead_code)] // Retained diagnostic state: no live reader today, kept with its sibling telemetry.
pub(crate) static SYSTEM_QUIT_MENU_WINDOW_JOB_RUN_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_MENU_WINDOW_JOB_RUN_NOT_INSTALLED: usize = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_MENU_WINDOW_JOB_RUN_INSTALLED_YES: usize = 1;
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_MENU_WINDOW_JOB_RUN_LOG_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_INGAME_TOP_WINDOW;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_OPTION_SETTING_WINDOW;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_SELECT_WINDOW;
/// Latched from the System->Quit->Load Profile route fire until ProfileSelect is reset, so
/// `switch_active` in the msgbox builder hook covers the load-confirm MessageBox built before the
/// MenuWindowJob::Run hook sets `SYSTEM_QUIT_PROFILE_SELECT_WINDOW` (unsuppressed, it crashes).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_FLOW_ACTIVE;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_SKIP_RESTORE_AFTER_QUICKLOAD_COUNT;
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_REAL_WINDOWS_HIDDEN;
#[cfg(feature = "quit-rows")]
pub(crate) static SYSTEM_QUIT_WINDOW_LIST_PUSH_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_WINDOW_LIST_PUSH_INSTALLED;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_WINDOW_LIST_PUSH_NOT_INSTALLED: usize = 0;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_WINDOW_LIST_PUSH_INSTALLED_YES: usize = 1;
#[cfg(feature = "quit-rows")]
/// `CS::ProfileLoadDialog` activation vtable target (2.7.2.0 `0x1409a5cc0`). This
/// builds/submits the native confirmation dialog for the selected profile.
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_RVA: u32 =
    er_title_flow::PROFILE_LOAD_ACTIVATE_RVA as u32;
#[cfg(feature = "quit-rows")]
/// `<lambda_4c99...>::operator()` (2.7.2.0 `0x1409a63e0`). This
/// only writes `*(dialog+0x1cc8+0x14c)=2` and `dialog+0x1e8=Success`, so it is allowed once the
/// load job itself is blocked.
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_RVA: u32 = 0x9a63e0;
#[cfg(feature = "quit-rows")]
/// `CS::MenuJobWithContext<LoadJobContext,...>::Run` (2.7.2.0 `0x1408281f0`). This is the load
/// job queued behind the native confirmation dialog; run in-world it crashes at
/// CSGaitemImp::Deserialize (1.16.2 `0x14067141a`).
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_RVA: u32 = 0x8281f0;
#[cfg(feature = "quit-rows")]
/// One-shot latch: set when we have invoked the native ProfileSelect close during a return-title
/// transition, so the per-tick handler closes it exactly once. Reset with the ProfileSelect state.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_FIRED;
/// Telemetry: number of native ProfileSelect close-finalize calls issued (expected 1 per flow).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_COUNT;
#[cfg(feature = "quit-rows")]
/// The load-only save routine `FUN_14067c590` (2.7.2.0),
/// called by `CS::MoveMapStep::DoSaveStuff` when `GameMan.saveState/b80 == 2`: it reads the slot's save
/// file and runs `PlayerGameData::Deserialize -> CSGaitemImp::Deserialize` (the in-world deserialize
/// that crashed at 1.16.2 0x67141a), then `warpRequested=true`. Guarded during the in-world
/// System->Quit->Load-Profile transition; forwarded at a clean title. The save path (DoSaveStuff
/// `IsSaveState1` branch) is separate.
pub(crate) const SYSTEM_QUIT_INWORLD_LOAD_RVA: u32 = 0x67c590;
#[cfg(feature = "quit-rows")]
pub(crate) static SYSTEM_QUIT_INWORLD_LOAD_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_INWORLD_LOAD_INSTALLED;
#[cfg(feature = "quit-rows")]
/// Claim states for [`SYSTEM_QUIT_INWORLD_LOAD_INSTALLED`], read by `mh_install_hook_once`'s
/// compare-exchange. The guard installs when a switch arms (many times a session), so a failure
/// rolls the flag back to NOT_INSTALLED and the next arm retries.
pub(crate) const SYSTEM_QUIT_INWORLD_LOAD_NOT_INSTALLED: usize = 0;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_INWORLD_LOAD_INSTALLED_YES: usize = 1;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_INWORLD_LOAD_SKIP_COUNT;
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_INWORLD_LOAD_ALLOW_COUNT;
#[cfg(feature = "quit-rows")]
/// Count of frames the menu-pump Run hook forced GameMan.saveState/b80 back to idle to abort a
/// half-started in-world load transition so the queued return-title chain can run.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_INWORLD_LOAD_ABORT_COUNT;
#[cfg(feature = "quit-rows")]
/// `CS::GameMan::RequestLoadSlot(slot)` -- the native setter that transitions GameMan.saveState/b80
/// 0->2 to request an in-world load of an explicit slot 0-9 (2.7.2.0 `FUN_14067c500`). It
/// validates the slot's ProfileSummary then calls the common arm worker (1.16.2
/// `FUN_140e6ec30(mgr, slot, 0)`) and, on success, writes `GLOBAL_GameMan->saveState
/// = 2`. Called from the per-frame MoveMapStep load steps (`STEP_LoadSaveData`, 1.16.1 dump
/// `FUN_140afb970`) once the confirmed ProfileSelect chain pushes the map machine into loading,
/// independent of the load job. saveState=2 makes `DoSaveStuff` deserialize and starts the
/// 02_904_NowLoading transition in the same frame, freezing the menu pump so the queued
/// return-title chain never runs; so during the in-world switch it is refused at the source. The
/// Continue/boot variants FUN_14067c590 (sentinel slot 10) and FUN_14067c870 (sentinel slot 0xb)
/// arm the boot/clean-title autoload and are not blocked. See bd
/// system-quit-loadjob-success-commits-phantom-load-2026-07-01.
pub(crate) const SYSTEM_QUIT_REQUEST_LOAD_SLOT_RVA: u32 = 0x67c500;
#[cfg(feature = "quit-rows")]
pub(crate) static SYSTEM_QUIT_REQUEST_LOAD_SLOT_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_REQUEST_LOAD_SLOT_INSTALLED;
#[cfg(feature = "quit-rows")]
/// Claim states for [`SYSTEM_QUIT_REQUEST_LOAD_SLOT_INSTALLED`] (rolled back on failure, like the
/// in-world-load sibling above).
pub(crate) const SYSTEM_QUIT_REQUEST_LOAD_SLOT_NOT_INSTALLED: usize = 0;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_REQUEST_LOAD_SLOT_INSTALLED_YES: usize = 1;
/// Count of in-world load requests we neutralized (returned "not armed") during the switch so
/// GameMan.saveState/b80 stayed 0 and no NowLoading transition started.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_REQUEST_LOAD_SLOT_BLOCK_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_REQUEST_LOAD_SLOT_ALLOW_COUNT;
#[cfg(feature = "quit-rows")]
pub(crate) static SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[cfg(feature = "quit-rows")]
pub(crate) static SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[cfg(feature = "quit-rows")]
pub(crate) static SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[allow(dead_code)] // Retained diagnostic state: no live reader today, kept with its sibling telemetry.
pub(crate) static SYSTEM_QUIT_GAMEMAN_LOAD_SAVE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[allow(dead_code)] // Retained diagnostic state: no live reader today, kept with its sibling telemetry.
pub(crate) static SYSTEM_QUIT_GAITEM_DESERIALIZE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[allow(dead_code)] // Retained diagnostic state: no live reader today, kept with its sibling telemetry.
pub(crate) static SYSTEM_QUIT_GAITEM_LOOKUP_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[allow(dead_code)] // Retained diagnostic state: no live reader today, kept with its sibling telemetry.
pub(crate) static SYSTEM_QUIT_GAITEM_FINALIZE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_INSTALLED;
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_INSTALLED;
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_INSTALLED;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_NOT_INSTALLED: usize = 0;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_INSTALLED_YES: usize = 1;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_NOT_INSTALLED: usize = 0;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_INSTALLED_YES: usize = 1;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_NOT_INSTALLED: usize = 0;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_INSTALLED_YES: usize = 1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAMEMAN_LOAD_SAVE_NOT_INSTALLED: usize = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAMEMAN_LOAD_SAVE_INSTALLED_YES: usize = 1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAMEMAN_LOAD_SAVE_DISABLED: usize = 2;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_DESERIALIZE_NOT_INSTALLED: usize = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_DESERIALIZE_INSTALLED_YES: usize = 1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_DESERIALIZE_DISABLED: usize = 2;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_LOOKUP_NOT_INSTALLED: usize = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_LOOKUP_INSTALLED_YES: usize = 1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_LOOKUP_DISABLED: usize = 2;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_FINALIZE_NOT_INSTALLED: usize = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_FINALIZE_INSTALLED_YES: usize = 1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SYSTEM_QUIT_GAITEM_FINALIZE_DISABLED: usize = 2;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_PICKER_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_SLOT_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_BLOCK_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_ALLOW_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_BLOCK_COUNT;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_JOB;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_LIST;
pub(crate) static SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_PROFILE_ID: AtomicUsize =
    AtomicUsize::new(usize::MAX);
#[cfg(feature = "quit-rows")]
/// Captured fourth constructor argument for native ProfileSelect LoadJob builder, mirrored from the
/// consumed LoadJobContext (`job+0x60`, originally `*(ProfileLoadDialog+0x1cc8)`).
pub(crate) static SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_CONTEXT_ARG: AtomicUsize =
    AtomicUsize::new(0);
pub(crate) static SYSTEM_QUIT_PROFILE_LOAD_JOB_POST_RETURN_TITLE_FIRED: AtomicUsize =
    AtomicUsize::new(0);
#[cfg(feature = "quit-rows")]
/// Guard on the native title Continue confirm `0x140b0fd50` (`CONTINUE_CONFIRM_RVA`): it only reads
/// GameMan+0xc30 -> owner+0xbc -> SetState(5) and picks no slot, so on its own it re-streams the
/// pre-switch GameMan/PlayerGameData state (bd
/// system-quit-cleantitle-load-is-stale-restream-not-slot-source-2026-07-02). While a switch is
/// active the hook first runs one synchronous `own_load_feed_deserialize` of the picked slot, so
/// ac0/c30/PGD all become that slot. Installed at attach; it also carries the continue-trace
/// `CAP continue_confirm` logging (one MinHook per address).
pub(crate) static SYSTEM_QUIT_CONTINUE_CONFIRM_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_INSTALLED;
#[cfg(feature = "quit-rows")]
pub(crate) static START_SYSTEM_QUIT_CONTINUE_CONFIRM_HOOK: Once = Once::new();
#[cfg(feature = "quit-rows")]
pub(crate) static START_SYSTEM_QUIT_CHILD_FINISH_TRACE_HOOK: Once = Once::new();
/// One-shot per armed switch: 0 = the fresh picked-slot deserialize has not yet run for the active
/// System->Quit switch (reset by `system_quit_arm_quickload_autoload`); 1 = it succeeded and the
/// confirm may stream. While 0, any confirm during an active switch first drives the deserialize.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE;
/// Count of fresh picked-slot deserializes driven by the confirm hook (1 per switch).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT;
#[cfg(feature = "quit-rows")]
/// One-shot guard for the menu-free switch reload (own_load_switch_reload_fire). After
/// return-title the warm-rebuilt TitleTopDialog never reaches Loop (press-start SceneObjProxy at
/// dialog+0xb78 unbound), so the picked slot goes through the boot load's native commit
/// (feed-deserialize -> continue_confirm -> SetState5) instead. compare_exchange(0,1) claims the
/// single attempt; reset per switch in system_quit_arm_quickload_autoload.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_SWITCH_MENU_FREE_RELOAD_FIRED;
/// Continuous in-world frames after own_load_switch_reload_fire committed the picked slot
/// (FRESH_DESER_DONE==1) while the switch phase is still armed. Once sustained, the phase resets to
/// idle and the arm clears, so the return-title chain cannot bounce the new world back to title.
/// Reset whenever the condition breaks (bd repeatability-menu-free-phase-reset-fix-2026-07-18).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_MENU_FREE_STABLE_TICKS;
/// Sustained in-world frames before latching the switch done (~1s): past a mid-stream player
/// flicker, well before the return-title chain's re-submit window (tens of seconds).
pub(crate) const SYSTEM_QUIT_MENU_FREE_STABLE_TICKS_THRESHOLD: usize = 60;
/// Count of confirms blocked because the fresh deserialize could not be proven (no save bytes /
/// parse failed / fingerprint not real); stale state would load the wrong character and autosave it
/// into the picked slot.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_BLOCK_COUNT;
/// Count of confirms forwarded to the native original (boot autoload, normal play, or post-deser).
/// This is the authoritative total world-load count for a session, boot included -- unlike the load
/// epoch, which skips the boot load. See `er_telemetry_core::load_count`.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT;
/// Bucket: forwards from outside the switch machine (the boot/title Continue).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_NON_SWITCH_COUNT;
/// Bucket: forwards that arrived while the previous world was still up.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_WORLD_UP_COUNT;
/// Switch forwards whose native requested-slot proof did not fire (carries the `FORWARD #n` label).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_UNPROVEN_FORWARD_COUNT;
pub(crate) use er_title_flow::SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE;
pub(crate) const SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED: usize = 1;
pub(crate) use er_title_flow::SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED;
pub(crate) use er_title_flow::SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_QUICKLOAD_PHASE;
/// Continuous in-world frames while a return-title reload is armed
/// (`SYSTEM_QUIT_QUICKLOAD_PHASE >= RETURN_TITLE_REQUESTED`) with the local player present. A
/// genuine return-title removes the player within ~1-2s; a spurious arm (the boot autoload's own
/// ProfileSelect navigation re-queuing the character it just loaded) leaves the player present.
/// Reset when no reload is armed (bd angre-reload-full-causal-chain-and-fix-2026-07-18).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_INWORLD_ARMED_STABLE_TICKS;
/// Armed+in-world frames after which a return-title is treated as spurious and disarmed (~5s:
/// above a real switch's ~1-2s arm->teardown, below the ~47s observed to the destructive submit).
pub(crate) const SYSTEM_QUIT_INWORLD_ARMED_DISARM_TICKS: usize = 300;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_INWORLD_ARMED_DISARM_COUNT;
/// 1 = the local player was absent when the return-title reload was armed
/// (`system_quit_arm_quickload_autoload`): the spurious boot self-reload, armed from the title.
/// A genuine in-world switch arms with the player present (0). The time-based disarm applies only
/// to 1, so it never cancels a genuine switch whose old world lingers.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_ARM_PLAYER_WAS_ABSENT;
/// Latch (0/1): we drove menuData+0x5d=1 to walk the child past 18 and are holding it until the child
/// leaves step 18, then we clear it -- a lingering 0x5d re-requests quit-to-title ~4s after the reload
/// commits (er-title-flow constants_return_title.rs:5-11), bouncing the freshly-loaded world back to title.
pub(crate) use er_telemetry_core::counters::ENDING_REQUEST_SET;
/// Runtime semaphore: >0 == the recovery fired (SET menuData+0x5d=1 at an mms18 stall) this run.
pub(crate) use er_telemetry_core::counters::ENDING_REQUEST_SET_COUNT;
/// The MoveMapStep pointer as resolved by write_oracle each telemetry write (the game task's own
/// title_owner scan can read a stale owner); consumed by the in-world finalize drive. 0 = unresolved.
pub(crate) use er_telemetry_core::counters::ORACLE_RELIABLE_INGAME_PTR;
pub(crate) use er_telemetry_core::counters::ORACLE_RELIABLE_MMS_PTR;
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT;
pub(crate) static SYSTEM_QUIT_QUICKLOAD_RETURN_TITLE_REQUEST_COUNT: AtomicUsize =
    AtomicUsize::new(0);
