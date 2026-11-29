use super::*;

mod fallback_drives;
use fallback_drives::own_stepper_idx10_fallbacks;

pub(crate) use er_telemetry_core::counters::COLD_CHAR_MOUNT_FILE_ARMED;
/// cold_char_mount_drive's MOUNT_PHASE + 1 (0 = never ran; 5 = PHASE_DONE), exported as
/// `oracle_cold_char_mount_phase` so the readiness watcher can tear down on the outcome.
pub(crate) use er_telemetry_core::counters::COLD_CHAR_MOUNT_PHASE_PUB;
/// Armed by `own_dispatch=1` in er-quickload-autoload.txt; see `own_dispatch_enabled`. (The
/// autoload file reaches the DLL under Proton where env vars may not.)
pub(crate) use er_telemetry_core::counters::OWN_DISPATCH_FILE_ARMED;
/// Armed by `own_load_continue=1`; see `own_load_continue_enabled`.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_CONTINUE_FILE_ARMED;
/// Armed by `own_load=1`; see `own_load_enabled`.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_FILE_ARMED;
pub(crate) use er_telemetry_core::counters::OWN_LOAD_FORCED_CONTINUE_HANDOFF_MS;
/// Armed by `own_load_install_job=1`; see `own_load_install_job_enabled`.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_INSTALL_JOB_FILE_ARMED;
/// Count of LoadGame-job install fires, exported as `oracle_own_load_install_job_fired`.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_INSTALL_JOB_FIRED;
/// `own_load_drive`'s phase + 1 (0 = never ran), exported as `oracle_own_load_phase` so the
/// readiness watcher can tear down on the outcome.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_PHASE_PUB;
/// Armed by `own_stepper=1` / `cold_char_mount=1` in er-quickload-autoload.txt.
pub(crate) use er_telemetry_core::counters::OWN_STEPPER_FILE_ARMED;
pub(crate) use er_telemetry_core::counters::PRODUCT_AUTOLOAD_ARMED;
pub(crate) use er_telemetry_core::counters::TFC_FORCED_CONTINUE_HANDOFF_MS;
/// Sentinel for an unreadable or not-yet-sampled world-load telemetry field, distinct from a real 0.
pub(crate) const OWN_LOAD_STREAM_FIELD_UNREAD: i64 = i64::MIN;
/// Per-frame own-load world-stream telemetry (fault-tolerant reads): after own_load_continue's
/// SetState5 the loading screen stalled with no spawn, and these show which pump values advance.
/// Title owner committed state (owner+0x48, == TITLE_OWNER_STATE_COMMITTED_OFFSET); 5 = PlayGame.
pub(crate) static OWN_LOAD_STREAM_OWNER_STATE: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// Title owner requested state (owner+0x4c, == TITLE_OWNER_STATE_OFFSET; written by continue_confirm).
pub(crate) static OWN_LOAD_STREAM_OWNER_REQ_STATE: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// MoveMapStep state = [[InGameStep(owner+0x2e8)+0xe8]+0x48]; the stall floor is 3 =
/// STEP_WorldResWait. UNREAD while the chain is null (before SetState5 builds it).
pub(crate) static OWN_LOAD_STREAM_MMS_STATE: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// Loaded-block count STEP_WorldResWait reads: [[[MoveMapStep+0xf0]+0x10]+0xb3140]. 0 = no block
/// registered yet; >0 = streaming. UNREAD if the resmgr chain is null.
pub(crate) static OWN_LOAD_STREAM_BLOCK_COUNT: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// The world coord/map-id MoveMapStep requests in STEP_WorldResWait ([[MoveMapStep+0xf0]+0x2c]).
/// byte3 == 0x0a means slot 9's m10 is being requested (loader/streaming issue); 0 means the saved
/// world position never loaded (coord issue). UNREAD if the chain is null.
pub(crate) static OWN_LOAD_STREAM_REQ_COORD: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// IO device in-flight word [iodev+0x10]. Non-zero == a save/world read is pending in the iodev.
/// At the observed stall this was 0 (iodev idle -> the stall is not in save-IO we bypassed).
pub(crate) static OWN_LOAD_STREAM_IO_INFLIGHT: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// IO device started-request handle [iodev+0x20]. Pairs with +0x18 as a *started* async-IO read.
pub(crate) static OWN_LOAD_STREAM_IO_REQHANDLE: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// GameMan+0xc30 saved-map id (the streamed map). Real (e.g. 0x1c000000) after a successful mount.
pub(crate) static OWN_LOAD_STREAM_C30: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// Monotonic count of frames the per-frame stall telemetry has sampled (since own_load armed). Pairs
/// with the values above: if frames climb but every value is frozen, that is a genuine stall.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_STREAM_FRAMES;
/// Local player resolved during the observe window: 1 = spawned, 0 = still loading, UNREAD = not
/// yet observed.
pub(crate) static OWN_LOAD_STREAM_PLAYER_PRESENT: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// InGameStep+0xd8 pending phase byte; with the requested BlockId below, tells whether
/// play_game_submit's handoff ran. UNREAD if InGameStep is null.
pub(crate) static OWN_LOAD_STREAM_INGAME_PHASE: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// InGameStep+0x100 requested BlockId (u32), read purely. == the saved BlockId (e.g. 0x1c000000) when
/// play_game_submit primed the request; 0/unset when it did not. UNREAD if InGameStep is null.
pub(crate) static OWN_LOAD_STREAM_REQ_BLOCKID: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// 1 = a block whose areaId equals the coord-derived target area (e.g. 0x1c for m28) is registered
/// in [resmgr+0xb3030]; 0 = registration gap (vs a streaming gap). UNREAD if the chain is null.
pub(crate) static OWN_LOAD_STREAM_TARGET_BLOCK_PRESENT: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// Set when `own_load_continue_fire` returns from continue_confirm. Gates the world-stream observer
/// in the per-frame game task, because own_stepper_idx10 stops ticking once SetState5 runs.
pub(crate) static OWN_LOAD_CONTINUE_FIRED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn mark_own_load_forced_continue_handoff() {
    OWN_LOAD_CONTINUE_FIRED.store(true, Ordering::SeqCst);
    let _ = OWN_LOAD_FORCED_CONTINUE_HANDOFF_MS.compare_exchange(
        0,
        crate::boot_view_epoch_ms(),
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
}

pub(crate) fn mark_tfc_forced_continue_handoff() {
    TFC_CONTINUE_FIRED.store(1, Ordering::SeqCst);
    let _ = TFC_FORCED_CONTINUE_HANDOFF_MS.compare_exchange(
        0,
        crate::boot_view_epoch_ms(),
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    mark_own_load_forced_continue_handoff();
}
/// InGameStep = *(owner+TITLE_OWNER_JOB_OFFSET), cached at fire time (already non-null then) for
/// the observer after the title task stops. 0 = not cached.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_INGAMESTEP_CACHED;
/// The title owner passed to continue_confirm, cached at fire time for the observer. 0 = not cached.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_OWNER_CACHED;
/// Armed by `own_load_pump=1`; see `own_load_pump_enabled`. Takes precedence over
/// own_load_install_job and own_load_continue.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_PUMP_FILE_ARMED;
/// The LoadGame job the game task pumps each frame (set by `own_load_pump_fire`). 0 = not built.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_PUMP_JOB;
/// Frames the recurring world-stream observer has run (the "frame=N" in its log line); separate
/// from OWN_LOAD_STREAM_FRAMES.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_STREAM_RECUR_FRAMES;
/// The MenuJobState the last `Run` pump returned (result+0x0): 1=Continue (still working), 2=Success
/// (done OK), 3=Failed. `i64::MIN` (UNREAD) before the first pump. Exposed as `oracle_own_load_pump_state`.
pub(crate) static OWN_LOAD_PUMP_STATE: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// The inner deser sub-code the last pump observed (result+0x4): 5/2/6 from the deser step. UNREAD before
/// the first pump. Exposed as `oracle_own_load_pump_subcode` for the 5/2/6 streaming-stage discriminator.
pub(crate) static OWN_LOAD_PUMP_SUBCODE: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(OWN_LOAD_STREAM_FIELD_UNREAD);
/// Count of `Run` pumps, exported as `oracle_own_load_pump_fired`.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_PUMP_FIRED;
/// Set once the pumped job reached Success/Failed and the one-shot transition ran. Exported as
/// `oracle_own_load_pump_done`.
pub(crate) static OWN_LOAD_PUMP_DONE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_AUTOLOAD_TICKS;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_CALLSITE_BASE_OK_TICKS;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_CALLSITE_LAST_SLOT;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_CALLSITE_SLOT_OK_TICKS;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_CALLSITE_TICKS;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_LAST_TITLE_IN_LOOP;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_LAST_TITLE_IN_TEXTFADEOUT;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_OWNER_TICKS;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_READY_BLOCKS;
pub(crate) use er_telemetry_core::counters::PRODUCT_CORE_READY_SUCCESSES;
pub(crate) use er_telemetry_core::counters::TITLE_OWNER_SCAN_ATTEMPTS;
pub(crate) use er_telemetry_core::counters::TITLE_OWNER_SCAN_LAST_STATE_BITS;
pub(crate) use er_telemetry_core::counters::TITLE_OWNER_SCAN_STATE_REJECTS;
pub(crate) use er_telemetry_core::counters::TITLE_OWNER_SCAN_TABLE_REJECTS;
pub(crate) use er_telemetry_core::counters::TITLE_OWNER_SCAN_VTABLE_HITS;
pub(crate) static MENU_CONTINUE_ENTRY: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_ITEM: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::MENU_WINDOW_JOB_CTOR_HITS;
pub(crate) use er_telemetry_core::counters::MENU_WINDOW_JOB_CTOR_SEMANTIC_HITS;
pub(crate) static MENU_WINDOW_JOB_CTOR_LAST_ITEM: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_CTOR_LAST_VT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_CTOR_LAST_FUNCTOR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_CTOR_LAST_DOCALL: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_CTOR_LAST_ACCEPT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::MENU_WINDOW_JOB_NATIVE_CTOR_B_CONTINUE_HITS;
pub(crate) use er_telemetry_core::counters::MENU_WINDOW_JOB_NATIVE_CTOR_B_HITS;
pub(crate) static MENU_WINDOW_JOB_NATIVE_CTOR_B_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_NATIVE_CTOR_B_LAST_ITEM: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_NATIVE_CTOR_B_LAST_OUT_SLOT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_NATIVE_CTOR_B_LAST_VT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_NATIVE_CTOR_B_LAST_FUNCTOR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_NATIVE_CTOR_B_LAST_DOCALL: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_NATIVE_CTOR_B_LAST_ACCEPT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::MENU_WINDOW_JOB_IDLE_CTOR_CONTINUE_HITS;
pub(crate) use er_telemetry_core::counters::MENU_WINDOW_JOB_IDLE_CTOR_HITS;
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_CONTINUE_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_CONTINUE_LAST_ITEM: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_CONTINUE_LAST_OUT_SLOT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_CONTINUE_LAST_DOCALL: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_CONTINUE_LAST_ACCEPT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::MENU_CONTINUE_IDLE_INSERT_HITS;
pub(crate) static MENU_CONTINUE_IDLE_INSERT_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_IDLE_INSERT_LAST_ARG0: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_IDLE_INSERT_LAST_ARG1: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_IDLE_INSERT_LAST_RET: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_IDLE_INSERT_LAST_ARG1_UPDATE_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_IDLE_INSERT_LAST_RET_UPDATE_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::TASK_ENQUEUE_GENERIC_HITS;
pub(crate) static TASK_ENQUEUE_GENERIC_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_LAST_ARG0: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_LAST_ARG0_POINTEE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_LAST_ARG1: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_LAST_RET: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE0_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE0_ARG0: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE0_ARG0_POINTEE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE0_ARG1: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE0_RET: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE1_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE1_ARG0: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE1_ARG0_POINTEE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE1_ARG1: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TASK_ENQUEUE_GENERIC_SAMPLE1_RET: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::TASK_ENQUEUE_GENERIC_IDLE_ITEM_MATCH_HITS;
pub(crate) static TASK_ENQUEUE_GENERIC_IDLE_ITEM_LAST_MATCH_KIND: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_LAST_ITEM: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_LAST_VT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_LAST_FUNCTOR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_LAST_DOCALL: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_WINDOW_JOB_IDLE_CTOR_LAST_ACCEPT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::MENU_ITEM_UPDATE_HITS;
pub(crate) use er_telemetry_core::counters::MENU_ITEM_UPDATE_SEMANTIC_HITS;
pub(crate) static MENU_ITEM_UPDATE_LAST_ITEM: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_ITEM_UPDATE_LAST_VT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_ITEM_UPDATE_LAST_FUNCTOR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_ITEM_UPDATE_LAST_DOCALL: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_ITEM_UPDATE_LAST_ACCEPT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_CANDIDATE_ITEM: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::MENU_CONTINUE_CANDIDATE_ACCEPT_CHANGES;
pub(crate) use er_telemetry_core::counters::MENU_CONTINUE_CANDIDATE_HITS;
pub(crate) use er_telemetry_core::counters::MENU_CONTINUE_CANDIDATE_IDLE_ACCEPT_HITS;
pub(crate) use er_telemetry_core::counters::MENU_CONTINUE_CANDIDATE_NATIVE_ACCEPT_HITS;
pub(crate) use er_telemetry_core::counters::MENU_CONTINUE_CANDIDATE_OTHER_ACCEPT_HITS;
pub(crate) static MENU_CONTINUE_CANDIDATE_LAST_ACCEPT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::TITLE_NATIVE_READY_PREDICATE_HITS;
pub(crate) static TITLE_NATIVE_READY_PREDICATE_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_NATIVE_READY_PREDICATE_LAST_THIS: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_NATIVE_READY_PREDICATE_LAST_VTABLE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_NATIVE_READY_PREDICATE_LAST_GETTER: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_NATIVE_READY_PREDICATE_LAST_OBJECT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::TITLE_NATIVE_READY_PREDICATE_LAST_FLAGS;
pub(crate) use er_telemetry_core::counters::TITLE_NATIVE_READY_PREDICATE_LAST_MASKED;
pub(crate) use er_telemetry_core::counters::TITLE_NATIVE_READY_PREDICATE_LAST_RET;
pub(crate) static B80_NATIVE_DISPATCHER_OWNER: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_ITEM_FIELD_LOG_COUNT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static B80_DISPATCHER2_OBSERVE_COUNT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static B80_DISPATCHER2_OBSERVE_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) static MENU_CONTINUE_FUNCTOR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_DOCALL: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_ROUTER: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static MENU_CONTINUE_INDEX: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static AUTOLOAD_PHASE_EPOCH: OnceLock<Instant> = OnceLock::new();
pub(crate) static OWN_STEPPER_MENU_BUILD_STARTED_MS: AtomicU64 =
    AtomicU64::new(PHASE_TIMER_UNSET_MS);
pub(crate) static OWN_STEPPER_S2_PHASE_STARTED_MS: AtomicU64 = AtomicU64::new(PHASE_TIMER_UNSET_MS);

pub(crate) const PHASE_TIMER_UNSET_MS: u64 = u64::MAX;
pub(crate) const PHASE_TIMER_ZERO_MS: u64 = 0;
pub(crate) const U64_MAX_AS_U128: u128 = u64::MAX as u128;

pub(crate) const PROFILE_SLOT_ACTIVATE_RVA: usize =
    ProfileLoadMenuRva::ProfileSlotActivate as usize;
pub(crate) const PROFILE_LOAD_JOB_RUN_RVA: usize = ProfileLoadMenuRva::LoadJobRun as usize;

/// One-shot guard for the autonomous open-menu (`maybe_auto_open_menu`).
pub(crate) use er_telemetry_core::counters::TFC_AUTO_MENU_OPENED;
/// One-shot guard for `maybe_fire_tfc_continue` (0 = not yet fired).
pub(crate) use er_telemetry_core::counters::TFC_CONTINUE_FIRED;
#[cfg(feature = "quit-rows")]
/// Log throttle for the dialog+0x50 load-vector readiness gate in `maybe_fire_tfc_continue`.
pub(crate) use er_telemetry_core::counters::TFC_LOAD_VEC_WAIT_TICKS;
/// Trampoline for the hooked TitleTopDialog::update (`title_update_detour` -> original). 0 = not hooked.
pub(crate) use er_telemetry_core::counters::TITLE_UPDATE_ORIG;

/// Detour for CS::TitleTopDialog::update (2.7.2.0 0x1409ac260, vtable slot 2): runs in the pump's
/// frame with the live dialog (rcx). The original first (sets up dialog state, drains menu jobs),
/// then the one-shot Continue build (`maybe_fire_tfc_continue`) with dialog+0x50 valid.
/// catch_unwind-wrapped so the pump always proceeds.
pub(crate) unsafe extern "system" fn title_update_detour(dialog: usize, delta: f32, input: usize) {
    // update reads the global accept byte and calls open_menu at the end of this frame; set from the
    // game task it races handlers that clear it, so arm it right before the original.
    if product_autoload_enabled()
        && let Ok(base) = game_module_base()
    {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            er_title_flow::maybe_set_title_accept_byte(base)
        }));
    }
    let orig_addr = TITLE_UPDATE_ORIG.load(Ordering::SeqCst);
    if orig_addr != TITLE_OWNER_SCAN_START_ADDRESS && orig_addr != 0 {
        let orig: unsafe extern "system" fn(usize, f32, usize) =
            unsafe { std::mem::transmute(orig_addr) };
        unsafe { orig(dialog, delta, input) };
    }
    if let Ok(base) = game_module_base() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            maybe_fire_tfc_continue(base)
        }));
    }
}

// ===== press-any-button advance (zero-input) =====
// The node-update/builder 0x1407ae4f0 (2.7.2.0) builds the MenuJobWait job into [step+0x130]; it
// completes when its predicate (1.16.2 0x1407a9200, `*rcx>=2`) sees [job+0x1e8]>=2, the press count
// the node bumps on the bound keycode [job+0x180]. Once the job is built and settled, write
// [job+0x1e8]=2 so it completes on its normal path. (Forcing the latch 0x143d8c740 instead skipped
// bookkeeping and crashed.)

/// Trampoline to the original PAB node-update. 0 = not hooked.
pub(crate) use er_telemetry_core::counters::PAB_ADVANCE_ORIG;

/// Detour for the press-any-button node-update 0x1407ae4f0. Calls the original (builds/updates the job
/// at `[step+0x130]`) then runs the gated, fail-closed, one-shot readiness advance. Pass-through return.
pub(crate) unsafe extern "system" fn pab_node_update_detour(
    step: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) -> usize {
    let orig_addr = PAB_ADVANCE_ORIG.load(Ordering::SeqCst);
    let ret = if orig_addr != TITLE_OWNER_SCAN_START_ADDRESS && orig_addr != 0 {
        let orig: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
            unsafe { std::mem::transmute(orig_addr) };
        unsafe { orig(step, rdx, r8, r9) }
    } else {
        0
    };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        pab_advance_try(step)
    }));
    // This detour is the one MinHook binding on 0x7ae4f0 (MENU_WINDOW_JOB_RUN_RVA ==
    // PAB_NODE_UPDATE_RVA), so it runs the System->Quit post-original work too:
    // `system_quit_menu_window_run_post` is the only writer of SYSTEM_QUIT_REAL_WINDOWS_HIDDEN and
    // SYSTEM_QUIT_PROFILE_SELECT_WINDOW. `step` is the MenuWindowJob `this`, `ret` the Run return.
    // Recursion-guarded: a Run re-entered from run_post's return-title submit must not re-run it.
    if crate::constants::TITLE_CUSTOM_COVER_RUN_RECURSION.load(Ordering::SeqCst) == 0 {
        crate::constants::TITLE_CUSTOM_COVER_RUN_RECURSION.store(1, Ordering::SeqCst);
        let n = crate::constants::PAB_RUN_POST_CALLS.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 || n.is_multiple_of(1200) {
            append_autoload_debug(format_args!(
                "pab-run-post: PAB detour (deterministic 0x7ae4f0 winner) drove system_quit_menu_window_run_post #{n}"
            ));
        }
        // The Save Game row's destination browser pump, on every build with the row (Save Game is a
        // vanilla row, not one of the cloned `quit-rows`). `crate::menu_window_run_gate` installs
        // this detour for it.
        #[cfg(feature = "save-game-row")]
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            er_quit_menu_core::save_picker_menu::save_flow_menu_pump()
        }));
        // Its body lives under `quit-rows`; a `save-game-row` build gets the equivalent pump from
        // `er_quit_menu_core::menu_pump::install_quit_menu_window_run_hook` (`layout_global_hooks`).
        #[cfg(feature = "quit-rows")]
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            crate::startup_hooks::system_quit_menu_window_run_post(step, ret)
        }));
        crate::constants::TITLE_CUSTOM_COVER_RUN_RECURSION.store(0, Ordering::SeqCst);
    }
    ret
}

#[derive(Clone, Copy)]
#[allow(dead_code)] // Retained: Decoded layout of one native Continue menu entry (entry/functor/do_call/router/index/cursor), beside the live NativeContinueItemAction.
pub(crate) struct NativeContinueEntry {
    pub(crate) entry: usize,
    pub(crate) functor: usize,
    pub(crate) do_call: usize,
    pub(crate) router: usize,
    pub(crate) index: usize,
    pub(crate) cursor: i32,
}

#[derive(Clone, Copy)]
pub(crate) struct NativeContinueItemAction {
    pub(crate) item: usize,
    pub(crate) result: usize,
    pub(crate) result_vt: usize,
    pub(crate) functor: usize,
    pub(crate) do_call: usize,
}

pub(crate) use er_title_flow::StartupModalBlockingState;

/// The own-stepper load driver, run in-context at idx10 (STEP_MenuJobWait, rcx=owner,
/// rdx=FD4Time) as a real FD4 step. See `own_stepper_idx10_fallbacks` for the phases.
pub(crate) unsafe extern "system" fn own_stepper_idx10(owner: usize, framectx: usize) {
    let n = OWN_STEPPER_CALLS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst) as u64;
    let base = OWN_STEPPER_BASE.load(Ordering::SeqCst);
    let phase = OWN_STEPPER_PHASE.load(Ordering::SeqCst);
    let gm = game_man_ptr_or_null();
    let read_gm = |off: usize| {
        if gm != TITLE_OWNER_SCAN_START_ADDRESS {
            unsafe { *((gm + off) as *const i32) }
        } else {
            TITLE_STATE_OWNER_GONE
        }
    };
    let c30 = read_gm(GAME_MAN_SAVED_MAP_C30_OFFSET);
    let b80 = read_gm(GAME_MAN_SAVE_STATE_B80_OFFSET);
    let pass_through = |force_log: bool| {
        if force_log || n % OWN_STEPPER_LOG_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS as u64 {
            append_autoload_debug(format_args!(
                "own_stepper: pass-through #{n} phase={phase} owner=0x{owner:x} c30=0x{c30:x} framectx=0x{framectx:x}"
            ));
        }
        let orig = OWN_STEPPER_ORIG_IDX10.load(Ordering::SeqCst);
        if orig != TITLE_OWNER_SCAN_START_ADDRESS {
            let f: unsafe extern "system" fn(usize, usize) = unsafe { std::mem::transmute(orig) };
            unsafe { f(owner, framectx) };
        }
    };
    let want_slot = OWN_STEPPER_SLOT.load(Ordering::SeqCst);
    own_stepper_idx10_fallbacks!(
        owner,
        framectx,
        n,
        base,
        phase,
        gm,
        c30,
        b80,
        want_slot,
        pass_through
    );
}
