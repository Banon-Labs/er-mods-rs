use std::{
    ffi::c_void,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::mh::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};
use crate::{
    APPEND_ONE_RVA, B80_DESERIALIZE_ORIG, B80_DISPATCHER2_OBSERVE_COUNT,
    B80_DISPATCHER2_OBSERVE_ORIG, B80_DISPATCHER2_RVA, B80_FULL_LOAD_INITIATOR_ORIG,
    B80_FULL_LOAD_INITIATOR_RVA, B80_LOAD_SAVE_DATA_INITIATOR_ORIG,
    B80_LOAD_SAVE_DATA_INITIATOR_RVA, B80_NATIVE_DISPATCHER_OWNER, B80_POLL_ORIG, B80_POLL_RVA,
    B80_PREVIEW_INITIATOR_ORIG, BLANK_SAVE_CONTAINER_REQUEST_RVA, BLOCKRES_GATE_2F_OFFSET,
    BLOCKRES_PHASE_35_OFFSET, BLOCKRES_PRIMARY_FILECAP_40_OFFSET,
    BLOCKRES_SECOND_FILECAP_48_OFFSET, BOOT_VIEW_OWN_MENU_LOAD_ACTIVE, BOOTSTRAP_DETAIL_DONE,
    BOOTSTRAP_DETAIL_START, BOOTSTRAP_EVENT_CONTINUE_TRACE_APPLIED,
    BOOTSTRAP_EVENT_CONTINUE_TRACE_APPLY_FAILED, BOOTSTRAP_EVENT_CONTINUE_TRACE_STARTED,
    CAP_APPEND_ONE_ORIG, CAP_BUILDER_ORIG, CAP_CSMENU_CTOR_ORIG, CAP_DIALOG_FACTORY_ORIG,
    CAP_LOAD_ACTIVATE_ORIG, CAP_LOAD_ACTIVATE2_ORIG, CAP_MENU_DESER_ORIG, CAP_REBUILD_ROWS_ORIG,
    CAP_SELECTOR_TICK_ORIG, CAP_SETSTATE_ORIG, COMBINED_LOAD_ORIG, CONTINUE_LOAD_ORIG,
    CS_EVENT_DEAD_RESET_STATE_8_OFFSET, CS_EVENT_MAN_DEAD_RESET_10_OFFSET,
    CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET, CS_MENU_MAN_GLOBAL_RVA,
    CS_MENU_MAN_MENU_DATA_OFFSET, CS_SESSION_MANAGER_PROTOCOL_STATE_10_OFFSET, CSFILE_ENQUEUE_RVA,
    CSFILE_HOLDER_8_OFFSET, CSFILE_QUEUE_ARRAY_E0_OFFSET, CSFILE_SINGLETON_RVA, CSMENU_CTOR_RVA,
    CURRENT_SLOT_LOAD_ORIG, DEAD_RESET_STATE_ENDING, DESERIALIZE_SLOT_RVA, EBL_REGISTRY_GLOBAL_RVA,
    ENDING_REQUEST_FORCE_FLAG_RVA, FIELDAREA_CURRENT_BLOCK_ID_2C_OFFSET, FILECAP_DATA_90_OFFSET,
    FILECAP_QUEUEFLAGS_89_OFFSET, FILECAP_STATUS_88_OFFSET, FILECAP_STATUS_LOADED,
    FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET, GAME_MAN_C30_UNSET, GAME_MAN_ENDING_FLAG_B7C_OFFSET,
    GAME_MAN_ENDING_FLAG_B7D_OFFSET, GAME_MAN_FLAG_B73_PROBE_OFFSET,
    GAME_MAN_FLAG_B75_PROBE_OFFSET, GAME_MAN_REQUESTED_SLOT_B78_OFFSET,
    GAME_MAN_SAVE_STATE_B80_OFFSET, GAME_MAN_SAVED_MAP_C30_OFFSET,
    GAME_MAN_WARP_REQUESTED_10_OFFSET, HOOK_ORIGINAL_UNSET, IN_WORLD_REACHED, IN_WORLD_REACHED_YES,
    INGAMESTEP_LOADLISTLIST_DLC02_240_OFFSET, INGAMESTEP_LOADLISTLIST_FILECAP_238_OFFSET,
    INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET, INGAMESTEP_WORLDINFO_OWNER_EMBED_250_OFFSET,
    INGAMESTEP_WORLDLOADLIST_VPATH_BASE_210_OFFSET, INGAMESTEP_WORLDLOADLIST_VPATH_SIZE_220_OFFSET,
    IODEV_GLOBAL_RVA, IODEV_INFLIGHT_10_OFFSET, IODEV_REQHANDLE_18_OFFSET,
    IODEV_REQHANDLE_20_OFFSET, LIVE_DIALOG_FACTORY_RVA, MAP_LOAD_ORIG, MENU_CONTINUE_WRAPPER_ORIG,
    MENU_ITEM_UPDATE_LOG_MAX, MENU_ITEM_UPDATE_ORIG, MENU_ITEM_UPDATE_RVA,
    MENU_NEW_OR_LOAD_WRAPPER_ORIG, MENU_OTHER_LOAD_WRAPPER_ORIG, MENU_TASK_NULL_PAYLOAD_PTR,
    MENU_TASK_NULL_STATE_QWORD, MENU_TASK_STATE_DELAY_OFFSET, MENU_TASK_STATE_PAYLOAD_CODE_OFFSET,
    MENU_TASK_STATE_PAYLOAD_PTR_OFFSET, MENU_TRACE_EVENT_INCREMENT, MENU_TRACE_EVENT_SEQ,
    MENU_TRACE_LAST_HOOK_RVA, MENU_TRACE_LAST_PAYLOAD_PTR, MENU_TRACE_LAST_SEQ,
    MENU_TRACE_LAST_STATE_QWORD, MENU_TRACE_LAST_TABLE_RVA, MENU_TRACE_LAST_THIS,
    MENU_WINDOW_CLOSE_WITH_FAILED_RVA, MENU_WINDOW_JOB_CTOR_ORIG, MENU_WINDOW_JOB_CTOR_RVA,
    MENU_WINDOW_JOB_IDLE_CTOR_ORIG, MENU_WINDOW_JOB_IDLE_CTOR_RVA,
    MENU_WINDOW_JOB_NATIVE_CTOR_B_ORIG, MENU_WINDOW_JOB_NATIVE_CTOR_B_RVA,
    MOUNT_GUARD_DESC_BITS_CLEAR_MASK, MOUNT_GUARD_DESC_BITS_OFFSET, MOUNT_GUARD_DESC_ID_OFFSET,
    MOUNT_GUARD_DESCRIPTOR_OFFSET, MOUNT_GUARD_DETECTOR_RVA, MOUNT_GUARD_SINGLETON_OFFSET,
    MOUNT_GUARD_STATE_ROOT_RVA, MOVEMAPSTEP_WORLDRES_F0_OFFSET, NATIVE_SUBMIT_ORIG,
    NO_SAFE_INPUT_CONFIRM_FRAMES, OWN_STEPPER_CALL_INC, OWN_STEPPER_DESER_FIRED,
    OWN_STEPPER_DESER_FIRED_OK, OWN_STEPPER_MOUNT_C30, POPULATE_BLOCKS_LIST_INPUT_COUNT_10_OFFSET,
    POPULATE_BLOCKS_LISTS_RVA, PROFILE_LOAD_JOB_RUN_RVA, ProfileLoadMenuRva, REBUILD_ROWS_RVA,
    REQUEST_SAVE_ORIG, RESULT_ACTION_BUILDER_ORIG, RESULT_ACTION_BUILDER_RVA,
    RESULT_EVENT_HANDLER_ORIG, RESULT_EVENT_HANDLER_RVA, RESULT_EVENT_WRAPPER_BUILDER_ORIG,
    RESULT_EVENT_WRAPPER_BUILDER_RVA, SAFE_INPUT_CONFIRM_FRAMES_REMAINING,
    SAFE_INPUT_CONFIRM_PULSE_SEQ, SAVE_LOAD_STATE_INIT_ORIG, SAVE_REQUEST_PROFILE_ORIG,
    SEQUENCE_ITER_ORIG, SEQUENCE_ITER_RVA, SESSION_PROTOCOL_STATE_WAIT_RELOAD, SET_SAVE_SLOT_ORIG,
    SWITCH_ORACLE_MMS_FINISH_HITS, SWITCH_ORACLE_MMS_INIT_HITS, TASK_ENQUEUE_ORIG,
    TITLE_NATIVE_READY_PREDICATE_ORIG, TITLE_NATIVE_READY_PREDICATE_RVA,
    TITLE_OWNER_SCAN_START_ADDRESS, TITLE_STATE_OWNER_GONE, TRACE_MENU_CONTINUE_WRAPPER_RVA,
    TRACE_MENU_NEW_OR_LOAD_WRAPPER_RVA, TRACE_MENU_OTHER_LOAD_WRAPPER_RVA, TRACE_TASK_ENQUEUE_RVA,
    TRACE_UNKNOWN_TABLE_RVA, WORLDRES_BLOCKRES_GETTER_RVA, WORLDRES_BLOCKRES_PHASE2_RVA,
    WORLDRES_ENTRY_CTOR_RVA, WORLDRES_RESMGR_10_OFFSET, append_autoload_debug,
    append_continue_trace, cap_append_one_hook, cap_builder_hook, cap_csmenu_ctor_hook,
    cap_dialog_factory_hook, cap_load_activate_hook, cap_load_activate2_hook, cap_menu_deser_hook,
    cap_menu_item_update_hook, cap_rebuild_rows_hook, cap_selector_tick_hook,
    cap_sequence_iter_hook, cap_setstate_hook, combined_load_hook, continue_load_hook,
    current_slot_load_hook, game_directory_path, game_man_ptr_or_null, game_module_base, game_rva,
    game_rva_for_hook, map_load_hook, menu_window_job_ctor_hook, menu_window_job_idle_ctor_hook,
    menu_window_job_native_ctor_b_hook, native_submit_hook, request_save_hook,
    result_action_builder_hook, result_event_handler_hook, result_event_wrapper_builder_hook,
    safe_read_i32, safe_read_u8, safe_read_u16, safe_read_usize, save_load_state_init_hook,
    save_request_profile_hook, set_save_slot_hook, task_enqueue_hook,
    title_native_ready_predicate_hook, trace_callers_summary, write_bootstrap_event,
};
use eldenring::cs::GameMan;

#[cfg(feature = "autoload")]
#[derive(Clone, Copy)]
pub(crate) struct MenuTraceSnapshot {
    pub(crate) seq: usize,
    pub(crate) hook_rva: usize,
    pub(crate) table_rva: usize,
    pub(crate) this_ptr: usize,
    pub(crate) state_qword: usize,
    pub(crate) payload_ptr: usize,
}

#[cfg(feature = "autoload")]
impl MenuTraceSnapshot {
    pub(crate) fn advanced_from(self, previous: Self) -> bool {
        self.seq != previous.seq
            || self.hook_rva != previous.hook_rva
            || self.table_rva != previous.table_rva
            || self.this_ptr != previous.this_ptr
            || self.state_qword != previous.state_qword
            || self.payload_ptr != previous.payload_ptr
    }

    pub(crate) fn barrier_id(self) -> String {
        format!(
            "hook_0x{:x}/table_{}",
            self.hook_rva,
            trace_rva_label(self.table_rva)
        )
    }

    pub(crate) fn summary(self) -> String {
        format!(
            "last_menu_seq={} hook_rva=0x{:x} table_rva={} this=0x{:x} state_qword=0x{:x} payload_ptr=0x{:x}",
            self.seq,
            self.hook_rva,
            trace_rva_label(self.table_rva),
            self.this_ptr,
            self.state_qword,
            self.payload_ptr
        )
    }
}

#[cfg(feature = "autoload")]
pub(crate) fn menu_trace_snapshot() -> MenuTraceSnapshot {
    MenuTraceSnapshot {
        seq: MENU_TRACE_LAST_SEQ.load(Ordering::SeqCst),
        hook_rva: MENU_TRACE_LAST_HOOK_RVA.load(Ordering::SeqCst),
        table_rva: MENU_TRACE_LAST_TABLE_RVA.load(Ordering::SeqCst),
        this_ptr: MENU_TRACE_LAST_THIS.load(Ordering::SeqCst),
        state_qword: MENU_TRACE_LAST_STATE_QWORD.load(Ordering::SeqCst),
        payload_ptr: MENU_TRACE_LAST_PAYLOAD_PTR.load(Ordering::SeqCst),
    }
}

pub(crate) fn trace_rva_label(rva: usize) -> String {
    if rva == TRACE_UNKNOWN_TABLE_RVA as usize {
        "unknown".to_owned()
    } else {
        format!("0x{rva:x}")
    }
}

#[cfg(feature = "autoload")]
pub(crate) fn append_confirm_probe(
    phase: &str,
    pulse_seq: usize,
    tick: u64,
    snapshot: MenuTraceSnapshot,
    advanced_after_pulse: Option<bool>,
) {
    let advanced =
        advanced_after_pulse.map_or_else(|| "unknown".to_owned(), |value| value.to_string());
    let line = format!(
        "confirm_probe phase={phase} pulse={pulse_seq} tick={tick} menu_condition[unknown_confirmable_modal] barrier_id={} observed_after_pulse={advanced} confirm_active={} {} {}",
        snapshot.barrier_id(),
        SAFE_INPUT_CONFIRM_FRAMES_REMAINING.load(Ordering::SeqCst) > NO_SAFE_INPUT_CONFIRM_FRAMES,
        snapshot.summary(),
        game_man_trace_summary()
    );
    append_autoload_debug(format_args!("{line}"));
    append_continue_trace(format_args!("{line}"));
}

pub(crate) unsafe fn menu_task_state_summary(this: *mut c_void) -> (usize, usize, String) {
    if this.is_null() {
        return (
            MENU_TASK_NULL_STATE_QWORD,
            MENU_TASK_NULL_PAYLOAD_PTR,
            "task_state{null=true}".to_owned(),
        );
    }
    let base = this.cast::<u8>();
    let state_qword = unsafe { *(base.cast::<usize>()) };
    let state_code = unsafe { *(base.cast::<i32>()) };
    let state_payload = unsafe { *(base.add(MENU_TASK_STATE_PAYLOAD_CODE_OFFSET).cast::<i32>()) };
    let delay_bits = unsafe { *(base.add(MENU_TASK_STATE_DELAY_OFFSET).cast::<u32>()) };
    let payload_ptr = unsafe { *(base.add(MENU_TASK_STATE_PAYLOAD_PTR_OFFSET).cast::<usize>()) };
    (
        state_qword,
        payload_ptr,
        format!(
            "task_state{{qword=0x{state_qword:x},code={state_code},payload={state_payload},delay_bits=0x{delay_bits:x},payload_ptr=0x{payload_ptr:x}}}"
        ),
    )
}

pub(crate) fn record_menu_trace_snapshot(
    seq: usize,
    hook_rva: u32,
    table_rva: u32,
    this: *mut c_void,
    state_qword: usize,
    payload_ptr: usize,
) {
    MENU_TRACE_LAST_SEQ.store(seq, Ordering::SeqCst);
    MENU_TRACE_LAST_HOOK_RVA.store(hook_rva as usize, Ordering::SeqCst);
    MENU_TRACE_LAST_TABLE_RVA.store(table_rva as usize, Ordering::SeqCst);
    MENU_TRACE_LAST_THIS.store(this as usize, Ordering::SeqCst);
    MENU_TRACE_LAST_STATE_QWORD.store(state_qword, Ordering::SeqCst);
    MENU_TRACE_LAST_PAYLOAD_PTR.store(payload_ptr, Ordering::SeqCst);
}

pub(crate) unsafe fn append_menu_semaphore_trace(
    hook_name: &str,
    phase: &str,
    hook_rva: u32,
    table_rva: u32,
    this: *mut c_void,
) {
    let seq = MENU_TRACE_EVENT_SEQ.fetch_add(MENU_TRACE_EVENT_INCREMENT, Ordering::SeqCst)
        + MENU_TRACE_EVENT_INCREMENT;
    let (state_qword, payload_ptr, task_state) = unsafe { menu_task_state_summary(this) };
    record_menu_trace_snapshot(seq, hook_rva, table_rva, this, state_qword, payload_ptr);
    append_continue_trace(format_args!(
        "menu_semaphore seq={seq} phase={phase} hook={hook_name} hook_rva=0x{hook_rva:x} table_rva={} this={this:p} barrier_id=hook_0x{hook_rva:x}/table_{} confirm_active={} pulse={} {} {} {}",
        trace_rva_label(table_rva as usize),
        trace_rva_label(table_rva as usize),
        SAFE_INPUT_CONFIRM_FRAMES_REMAINING.load(Ordering::SeqCst) > NO_SAFE_INPUT_CONFIRM_FRAMES,
        SAFE_INPUT_CONFIRM_PULSE_SEQ.load(Ordering::SeqCst),
        task_state,
        trace_callers_summary(),
        game_man_trace_summary()
    ));
}

pub(crate) fn game_man_trace_summary() -> String {
    // Named fields come from the upstream typed layout; b73/b74/b75/bb8/bbc/bc0/bc4 are
    // upstream-unnamed, so they stay hand-decoded.
    const GAME_MAN_SAVE_SLOT_OFFSET: usize = core::mem::offset_of!(GameMan, save_slot);
    const GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_OFFSET: usize =
        core::mem::offset_of!(GameMan, requested_save_slot_load_index);
    const GAME_MAN_SAVE_STATE_OFFSET: usize = core::mem::offset_of!(GameMan, save_state);
    const GAME_MAN_FLAG_B72_OFFSET: usize = core::mem::offset_of!(GameMan, save_requested);
    const GAME_MAN_FLAG_B73_OFFSET: usize = GAME_MAN_FLAG_B73_PROBE_OFFSET;
    const GAME_MAN_FLAG_B74_OFFSET: usize = GAME_MAN_FLAG_B73_OFFSET + core::mem::size_of::<u8>();
    const GAME_MAN_FLAG_B75_OFFSET: usize = GAME_MAN_FLAG_B75_PROBE_OFFSET;
    const GAME_MAN_FLAG_BC4_OFFSET: usize = crate::GAME_MAN_FLAG_BC4_OFFSET;
    const GAME_MAN_FLAG_BB8_OFFSET: usize = GAME_MAN_FLAG_BC4_OFFSET
        - core::mem::size_of::<u32>()
        - core::mem::size_of::<u32>()
        - core::mem::size_of::<u32>();
    const GAME_MAN_FLAG_BBC_OFFSET: usize = GAME_MAN_FLAG_BB8_OFFSET + core::mem::size_of::<u32>();
    const GAME_MAN_FLAG_BC0_OFFSET: usize = GAME_MAN_FLAG_BBC_OFFSET + core::mem::size_of::<u32>();

    unsafe {
        let game_man = game_man_ptr_or_null() as *const u8;
        if game_man.is_null() {
            return "gm=null".to_owned();
        }

        let read_i32 = |offset: usize| *(game_man.add(offset) as *const i32);
        let read_u8 = |offset: usize| *game_man.add(offset);
        let requested_slot_index = read_i32(GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_OFFSET);
        let save_state = read_i32(GAME_MAN_SAVE_STATE_OFFSET);
        format!(
            "gm={game_man:p} slot={} req_idx={} b78={} state={} b80={} flags{{b72={},b73={},b74={},b75={},bb8={}}} bbc={} bc0={} bc4={}",
            read_i32(GAME_MAN_SAVE_SLOT_OFFSET),
            requested_slot_index,
            requested_slot_index,
            save_state,
            save_state,
            read_u8(GAME_MAN_FLAG_B72_OFFSET),
            read_u8(GAME_MAN_FLAG_B73_OFFSET),
            read_u8(GAME_MAN_FLAG_B74_OFFSET),
            read_u8(GAME_MAN_FLAG_B75_OFFSET),
            read_u8(GAME_MAN_FLAG_BB8_OFFSET),
            read_i32(GAME_MAN_FLAG_BBC_OFFSET),
            read_i32(GAME_MAN_FLAG_BC0_OFFSET),
            read_i32(GAME_MAN_FLAG_BC4_OFFSET),
        )
    }
}

pub(crate) unsafe fn create_continue_trace_hook(
    _hooks: &mut Vec<MhHook>,
    name: &str,
    rva: u32,
    hook_impl: *mut c_void,
    original: &'static AtomicUsize,
) {
    // Unresolved, so `register_union_hook` owns the single build check (the 2.7.2.0 detour
    // allowlist); resolving twice once unioned a hot Scaleform function (2026-08-30).
    let Ok(addr) = game_rva_for_hook(rva) else {
        append_continue_trace(format_args!("hook {name}: failed to resolve rva=0x{rva:x}"));
        return;
    };
    // These trace observers hook the same functions as product hooks (e.g. cap_load_activate on
    // 0x9a5cc0), so they register through the union and chain rather than race for the MinHook slot.
    let handler_fn: crate::mh::UnionFn =
        unsafe { std::mem::transmute::<*mut c_void, crate::mh::UnionFn>(hook_impl) };
    match unsafe { crate::mh::register_union_hook(addr, handler_fn, original) } {
        Ok(()) => append_continue_trace(format_args!("hook {name}: unioned on 0x{addr:x}")),
        Err(status) => append_continue_trace(format_args!(
            "hook {name}: union register failed at 0x{addr:x}: {status:?}"
        )),
    }
}

pub(crate) fn install_continue_trace_hooks() {
    write_bootstrap_event(
        BOOTSTRAP_EVENT_CONTINUE_TRACE_STARTED,
        BOOTSTRAP_DETAIL_START,
    );
    // ELDEN RING 2.7.2.0 RVAs. The save-path labels match er-reload-trace's spelling
    // (`save_dispatch_*`, `save_write_to_slot`), and `check-autoload-happy-path.py` pins several
    // names here. Labels nothing else reads end in the 2.7.2.0 address they hook.
    const MENU_CONTINUE_WRAPPER_RVA: u32 = TRACE_MENU_CONTINUE_WRAPPER_RVA;
    const MENU_NEW_OR_LOAD_WRAPPER_RVA: u32 = TRACE_MENU_NEW_OR_LOAD_WRAPPER_RVA;
    const MENU_OTHER_LOAD_WRAPPER_RVA: u32 = er_save_loader::MENU_OTHER_LOAD_WRAPPER_RVA;
    const SET_SAVE_SLOT_RVA: u32 = er_save_loader::SET_SAVE_SLOT_RVA;
    const SAVE_REQUEST_PROFILE_RVA: u32 = er_save_loader::SAVE_REQUEST_PROFILE_RVA;
    const REQUEST_SAVE_RVA: u32 = er_save_loader::REQUEST_SAVE_RVA;
    const SAVE_DISPATCH_SYSTEM_RVA: u32 = er_game_base::rva::SAVE_DISPATCH_SYSTEM_RVA as u32;
    // 0x67ca50 writes a save, it does not load one (decompile evidence on `SAVE_WRITE_TO_SLOT_RVA`,
    // constants/stats_panel_text.rs). Labelled "save_write_to_slot" here and in er-reload-trace.
    const SAVE_WRITE_TO_SLOT_RVA: u32 = 0x0067ca50;
    const SAVE_DISPATCH_COMBINED_RVA: u32 = er_game_base::rva::SAVE_DISPATCH_COMBINED_RVA as u32;
    const SAVE_DISPATCH_ENTRY0B_RVA: u32 = er_game_base::rva::SAVE_DISPATCH_ENTRY0B_RVA as u32;
    const SAVE_LOAD_STATE_INIT_RVA: u32 = er_save_loader::SAVE_LOAD_STATE_INIT_RVA;

    append_continue_trace(format_args!(
        "install_continue_trace_hooks begin {}",
        game_man_trace_summary()
    ));

    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_continue_trace(format_args!("MH_Initialize failed: {status:?}"));
            return;
        }
    }

    let mut hooks = Vec::new();
    unsafe {
        create_continue_trace_hook(
            &mut hooks,
            "menu_continue_wrapper",
            MENU_CONTINUE_WRAPPER_RVA,
            menu_continue_wrapper_hook as *mut c_void,
            &MENU_CONTINUE_WRAPPER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "menu_new_or_load_wrapper",
            MENU_NEW_OR_LOAD_WRAPPER_RVA,
            menu_new_or_load_wrapper_hook as *mut c_void,
            &MENU_NEW_OR_LOAD_WRAPPER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "menu_other_load_wrapper",
            MENU_OTHER_LOAD_WRAPPER_RVA,
            menu_other_load_wrapper_hook as *mut c_void,
            &MENU_OTHER_LOAD_WRAPPER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "native_submit",
            MENU_WINDOW_CLOSE_WITH_FAILED_RVA as u32,
            native_submit_hook as *mut c_void,
            &NATIVE_SUBMIT_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "result_event_handler",
            RESULT_EVENT_HANDLER_RVA,
            result_event_handler_hook as *mut c_void,
            &RESULT_EVENT_HANDLER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "result_action_builder",
            RESULT_ACTION_BUILDER_RVA,
            result_action_builder_hook as *mut c_void,
            &RESULT_ACTION_BUILDER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "result_event_wrapper_builder",
            RESULT_EVENT_WRAPPER_BUILDER_RVA,
            result_event_wrapper_builder_hook as *mut c_void,
            &RESULT_EVENT_WRAPPER_BUILDER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "task_enqueue",
            TRACE_TASK_ENQUEUE_RVA,
            task_enqueue_hook as *mut c_void,
            &TASK_ENQUEUE_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "set_save_slot",
            SET_SAVE_SLOT_RVA,
            set_save_slot_hook as *mut c_void,
            &SET_SAVE_SLOT_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "save_request_profile",
            SAVE_REQUEST_PROFILE_RVA,
            save_request_profile_hook as *mut c_void,
            &SAVE_REQUEST_PROFILE_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "request_save",
            REQUEST_SAVE_RVA,
            request_save_hook as *mut c_void,
            &REQUEST_SAVE_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "save_dispatch_system",
            SAVE_DISPATCH_SYSTEM_RVA,
            current_slot_load_hook as *mut c_void,
            &CURRENT_SLOT_LOAD_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "save_write_to_slot",
            SAVE_WRITE_TO_SLOT_RVA,
            continue_load_hook as *mut c_void,
            &CONTINUE_LOAD_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "save_dispatch_combined",
            SAVE_DISPATCH_COMBINED_RVA,
            combined_load_hook as *mut c_void,
            &COMBINED_LOAD_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "save_dispatch_entry0b",
            SAVE_DISPATCH_ENTRY0B_RVA,
            map_load_hook as *mut c_void,
            &MAP_LOAD_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "save_load_state_init",
            SAVE_LOAD_STATE_INIT_RVA,
            save_load_state_init_hook as *mut c_void,
            &SAVE_LOAD_STATE_INIT_ORIG,
        );
        // b80 save-mount capture: the functions that drive the slot deserialize (call order, args,
        // which populates io18/io20, which transitions b80, which applies the character).
        create_continue_trace_hook(
            &mut hooks,
            "b80_preview",
            BLANK_SAVE_CONTAINER_REQUEST_RVA as u32,
            b80_preview_initiator_hook as *mut c_void,
            &B80_PREVIEW_INITIATOR_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "b80_loadsavedata",
            B80_LOAD_SAVE_DATA_INITIATOR_RVA as u32,
            b80_loadsavedata_hook as *mut c_void,
            &B80_LOAD_SAVE_DATA_INITIATOR_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "b80_fullload_67c4a0",
            B80_FULL_LOAD_INITIATOR_RVA as u32,
            b80_fullload_hook as *mut c_void,
            &B80_FULL_LOAD_INITIATOR_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "b80_poll",
            B80_POLL_RVA as u32,
            b80_poll_hook as *mut c_void,
            &B80_POLL_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "b80_deserialize",
            DESERIALIZE_SLOT_RVA as u32,
            b80_deserialize_hook as *mut c_void,
            &B80_DESERIALIZE_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "b80_dispatcher2_afd060_observe",
            B80_DISPATCHER2_RVA as u32,
            b80_dispatcher2_observe_hook as *mut c_void,
            &B80_DISPATCHER2_OBSERVE_ORIG,
        );
        // The c30_writer 0x67d070 hook is installed at attach by install_c30_writer_hook; a second
        // MhHook::new on the same address would fail.
        // Menu-UI capture: this-pointers, construction order and call sequence for SetState,
        // Continue confirm, ProfileLoadDialog activate (both variants), the Load-Game builder, the
        // selector-step tick, and the mount.
        const CAP_SETSTATE_RVA: u32 = 0x00b0f530;
        const CAP_LOAD_ACTIVATE_RVA: u32 = 0x009a5cc0;
        const CAP_LOAD_ACTIVATE2_RVA: u32 = 0x009ade60;
        const CAP_BUILDER_RVA: u32 = 0x008279b0;
        const CAP_LOAD_JOB_RUN_RVA: u32 = PROFILE_LOAD_JOB_RUN_RVA as u32;
        const CAP_MENU_DESER_RVA: u32 = ProfileLoadMenuRva::MenuDeser as u32;
        const CAP_DIALOG_FACTORY_RVA: u32 = LIVE_DIALOG_FACTORY_RVA as u32;
        create_continue_trace_hook(
            &mut hooks,
            "cap_setstate",
            CAP_SETSTATE_RVA,
            cap_setstate_hook as *mut c_void,
            &CAP_SETSTATE_ORIG,
        );
        // The continue_confirm 0x140b0fd50 hook is installed at attach by
        // install_system_quit_continue_confirm_hook (the System->Quit switch needs it in every run),
        // which also emits this trace set's "CAP continue_confirm" line.
        create_continue_trace_hook(
            &mut hooks,
            "cap_load_activate",
            CAP_LOAD_ACTIVATE_RVA,
            cap_load_activate_hook as *mut c_void,
            &CAP_LOAD_ACTIVATE_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "cap_load_activate2",
            CAP_LOAD_ACTIVATE2_RVA,
            cap_load_activate2_hook as *mut c_void,
            &CAP_LOAD_ACTIVATE2_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "cap_builder",
            CAP_BUILDER_RVA,
            cap_builder_hook as *mut c_void,
            &CAP_BUILDER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "cap_selector_tick",
            CAP_LOAD_JOB_RUN_RVA,
            cap_selector_tick_hook as *mut c_void,
            &CAP_SELECTOR_TICK_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "cap_menu_deser",
            CAP_MENU_DESER_RVA,
            cap_menu_deser_hook as *mut c_void,
            &CAP_MENU_DESER_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "cap_dialog_factory",
            CAP_DIALOG_FACTORY_RVA,
            cap_dialog_factory_hook as *mut c_void,
            &CAP_DIALOG_FACTORY_ORIG,
        );
        // MenuWindowJob ctor 0x1407adbf0: latch semantic Continue items at construction before
        // the first updated/idle title input leaf can poison MENU_CONTINUE_ITEM.
        create_continue_trace_hook(
            &mut hooks,
            "cap_menu_window_job_ctor",
            MENU_WINDOW_JOB_CTOR_RVA,
            menu_window_job_ctor_hook as *mut c_void,
            &MENU_WINDOW_JOB_CTOR_ORIG,
        );
        // MenuWindowJob native-accept ctor variant 0x1407ade30: observe/latch semantic Continue
        // rows built by the sibling constructor that also installs native accept 0x1407aeb40.
        create_continue_trace_hook(
            &mut hooks,
            "cap_menu_window_job_native_ctor_b",
            MENU_WINDOW_JOB_NATIVE_CTOR_B_RVA,
            menu_window_job_native_ctor_b_hook as *mut c_void,
            &MENU_WINDOW_JOB_NATIVE_CTOR_B_ORIG,
        );
        // MenuWindowJob idle ctor 0x1407ae2b0: static RE shows this neighboring constructor
        // installs the constant-false accept predicate 0x1407af0a0. Observe it separately so a
        // Continue-looking row with idle accept can be attributed to the disabled native path.
        create_continue_trace_hook(
            &mut hooks,
            "cap_menu_window_job_idle_ctor",
            MENU_WINDOW_JOB_IDLE_CTOR_RVA,
            menu_window_job_idle_ctor_hook as *mut c_void,
            &MENU_WINDOW_JOB_IDLE_CTOR_ORIG,
        );
        // Title native-ready predicate 0x140734450: the native title builder calls this on
        // title_dialog+0x2610 before constructing native-accept rows.
        create_continue_trace_hook(
            &mut hooks,
            "cap_title_native_ready",
            TITLE_NATIVE_READY_PREDICATE_RVA,
            title_native_ready_predicate_hook as *mut c_void,
            &TITLE_NATIVE_READY_PREDICATE_ORIG,
        );
        // Menu-item Update 0x1407ae4f0: capture the live Load-Game item (functor ->
        // dialog_factory) by letting the native pump walk its own CSMenu tree.
        create_continue_trace_hook(
            &mut hooks,
            "cap_menu_item_update_7ae4f0",
            MENU_ITEM_UPDATE_RVA,
            cap_menu_item_update_hook as *mut c_void,
            &MENU_ITEM_UPDATE_ORIG,
        );
        // Sequence child-iterator 0x1407ab520: enumerate every Sequence's children to capture
        // the Load-Game leaf d180 even though it does not tick (only the focused entry ticks
        // the leaf Update above).
        create_continue_trace_hook(
            &mut hooks,
            "cap_sequence_iter_7ab520",
            SEQUENCE_ITER_RVA,
            cap_sequence_iter_hook as *mut c_void,
            &SEQUENCE_ITER_ORIG,
        );
        // CSMenu controller ctor 0x140907720: latch router_this (owns the selectable-row vector
        // at +0x1290) -- it is not field-linked from the TitleTopDialog, so capturing it at
        // construction is how the own-stepper reaches the Continue/Load rows zero-input.
        create_continue_trace_hook(
            &mut hooks,
            "cap_csmenu_ctor_907720",
            CSMENU_CTOR_RVA,
            cap_csmenu_ctor_hook as *mut c_void,
            &CAP_CSMENU_CTOR_ORIG,
        );
        // Row-push functions (reliable .text): if either fires headless the rows materialize
        // zero-input; if neither does, the interactive menu controller is input-instantiated.
        create_continue_trace_hook(
            &mut hooks,
            "cap_rebuild_rows_78e5f0",
            REBUILD_ROWS_RVA,
            cap_rebuild_rows_hook as *mut c_void,
            &CAP_REBUILD_ROWS_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "cap_append_one_7901d0",
            APPEND_ONE_RVA,
            cap_append_one_hook as *mut c_void,
            &CAP_APPEND_ONE_ORIG,
        );
        // MoveMapStep child edges: InGameStep step 6 STEP_MoveMap_Init creates the child, step 8
        // STEP_MoveMap_Finish fires when its load completes (on the softlock Finish never fires).
        // Once per world load, so no timing perturbation (detouring the hot Execute pump, 1.16.2
        // 0x140b0bd60, froze the title machine, submit.rs run 305).
        create_continue_trace_hook(
            &mut hooks,
            "mms_step_init_aed8f0",
            MMS_STEP_INIT_RVA,
            mms_step_init_hook as *mut c_void,
            &MMS_STEP_INIT_ORIG,
        );
        create_continue_trace_hook(
            &mut hooks,
            "mms_step_finish_aed820",
            MMS_STEP_FINISH_RVA,
            mms_step_finish_hook as *mut c_void,
            &MMS_STEP_FINISH_ORIG,
        );
        // The child's STEP_Cleanup (MoveMapStep step 18->19 exit), logging the GameMan load-in
        // signals; on the re-load lock the incoming child parks at 18 and never reaches it.
        create_continue_trace_hook(
            &mut hooks,
            "mms_child_cleanup_af6f20",
            MMS_CHILD_CLEANUP_RVA,
            mms_child_cleanup_hook as *mut c_void,
            &MMS_CHILD_CLEANUP_ORIG,
        );
        // World-RES populate source-builder (2.7.2.0 0x66ce10): the one function that (re)creates
        // the +0xce0 per-block res WorldResWait waits on; it early-outs when its MSB-list count
        // (arg2+0x10) is 0 (full on load 1, 0 for the dest on the in-game reload). Read-only.
        create_continue_trace_hook(
            &mut hooks,
            "populate_blocks_lists_66ce10",
            POPULATE_BLOCKS_LISTS_RVA,
            populate_blocks_lists_hook as *mut c_void,
            &POPULATE_BLOCKS_LISTS_ORIG,
        );
        // Load-state entry ctor (0x6623e0): whether the destination area-0x1c entry is re-created on
        // the reload. 2 register args (rcx=entry, rdx=descNode), so 4-arg forwarding is safe.
        // Do not hook the world block ctor (1.16.2 0x62ec00): its count/base are stack args
        // (0x68/0x70(%rsp)), which a 4-register forwarder loses (AV, 2026-07-17).
        create_continue_trace_hook(
            &mut hooks,
            "worldres_entry_ctor_6623e0",
            WORLDRES_ENTRY_CTOR_RVA,
            worldres_entry_ctor_hook as *mut c_void,
            &WORLDRES_ENTRY_CTOR_ORIG,
        );
        // The block-res getter, with its search key. Change-detected; it is a hot path.
        create_continue_trace_hook(
            &mut hooks,
            "worldres_blockres_getter_630770",
            WORLDRES_BLOCKRES_GETTER_RVA,
            worldres_blockres_getter_hook as *mut c_void,
            &WORLDRES_BLOCKRES_GETTER_ORIG,
        );
        // WorldBlockRes phase-2 handler: bounded teardown/reload retry when the file cap is loaded but
        // its data +0x90 is null. Inert unless armed.
        create_continue_trace_hook(
            &mut hooks,
            "worldres_blockres_phase2_616af0",
            WORLDRES_BLOCKRES_PHASE2_RVA,
            blockres_phase2_hook as *mut c_void,
            &BLOCKRES_PHASE2_ORIG,
        );
        // Do not detour MountEblArchive (0x1efc00): me3 already hooks mount_ebl, and a second
        // detour crashed boot (RIP-outside-.text stack overflow, 2026-07-17). Use the read-only
        // CAPSTATE-SUBSYS globals or a sw-breakpoint.
        // Map-mount change-detector 0x14082ea50 (clean leaf compare fn): each gate's
        // controller/descriptor/al, to find the m28 map-mount gate (al 1->0).
        create_continue_trace_hook(
            &mut hooks,
            "mount_guard_detector_82ea50",
            MOUNT_GUARD_DETECTOR_RVA,
            mount_guard_detector_hook as *mut c_void,
            &MOUNT_GUARD_DETECTOR_ORIG,
        );
        // Do not detour the map-load orchestrator 0x82f090: a forwarding detour stalls the first
        // autoload at "Preparing Save" (2026-07-17). Observe it via a sw-breakpoint on
        // MountEblArchive 0x1efc00 (the stack shows the 1.16.2 0x82dc1c caller chain).
    }

    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            write_bootstrap_event(
                BOOTSTRAP_EVENT_CONTINUE_TRACE_APPLIED,
                BOOTSTRAP_DETAIL_DONE,
            );
            append_continue_trace(format_args!(
                "install_continue_trace_hooks applied count={} {}",
                hooks.len(),
                game_man_trace_summary()
            ));
        }
        status => {
            let detail = format!("MH_ApplyQueued failed: {status:?}");
            write_bootstrap_event(BOOTSTRAP_EVENT_CONTINUE_TRACE_APPLY_FAILED, &detail);
            append_continue_trace(format_args!("{detail}"));
        }
    }

    std::mem::forget(hooks);
}

/// MoveMapStep child STEP_Cleanup, 2.7.2.0 RVA. Fires when a
/// child leaves the resident STEP_MoveMap(18) toward Finish -- the load-in completion (or teardown) edge.
const MMS_CHILD_CLEANUP_RVA: u32 = 0xaf6f20;
pub(crate) use er_telemetry_core::counters::MMS_CHILD_CLEANUP_ORIG;

/// Logs the GameMan load-in signals as a MoveMapStep child (`this`) advances out of STEP_MoveMap.
pub(crate) unsafe extern "system" fn mms_child_cleanup_hook(
    this: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    if BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0 {
        let gm = game_man_ptr_or_null();
        let rd = |off: usize| {
            if gm != 0 {
                unsafe { safe_read_u8(gm + off) }
                    .map(|v| v as i32)
                    .unwrap_or(-1)
            } else {
                -1
            }
        };
        // Return-title byte (menuData+0x5d) and force latch (0x3d8c740); warp/b7c/b7d read 0 even
        // on a successful advance.
        let menudata = game_rva(CS_MENU_MAN_GLOBAL_RVA as u32)
            .ok()
            .and_then(|p| unsafe { safe_read_usize(p) })
            .filter(|&m| m > 0x10000)
            .and_then(|m| unsafe { safe_read_usize(m + CS_MENU_MAN_MENU_DATA_OFFSET) })
            .filter(|&d| d > 0x10000);
        let rt5d = menudata
            .and_then(|d| unsafe { safe_read_u8(d + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) })
            .map(|v| v as i32)
            .unwrap_or(-1);
        let force = game_rva(ENDING_REQUEST_FORCE_FLAG_RVA as u32)
            .ok()
            .and_then(|p| unsafe { safe_read_u8(p) })
            .map(|v| v as i32)
            .unwrap_or(-1);
        // Two more of the nine terms the ending evaluator ORs into `cVar10` (table in
        // `constants_return_title.rs`); the five above read 0 at the black-screen advance in three
        // runs, and two others are statically dead (1.16.2 `FUN_140e2aa70`, `FUN_140e62aa0`:
        // `return 0;`). `-1` means "could not resolve or read", not zero.
        let base = game_module_base().unwrap_or(0);
        let session_proto = if base == 0 {
            -1
        } else {
            let manager = er_game_base::mem::read_global_ptr(
                base,
                er_game_base::rva::CS_SESSION_MANAGER_GLOBAL_RVA,
                "CS_SESSION_MANAGER_GLOBAL_RVA",
            );
            if manager == 0 {
                -1
            } else {
                unsafe { safe_read_i32(manager + CS_SESSION_MANAGER_PROTOCOL_STATE_10_OFFSET) }
                    .unwrap_or(-1)
            }
        };
        let dead_reset = if base == 0 {
            -1
        } else {
            let event_man = er_game_base::mem::read_global_ptr(
                base,
                er_game_base::rva::CS_EVENT_MAN_GLOBAL_RVA,
                "CS_EVENT_MAN_GLOBAL_RVA",
            );
            if event_man == 0 {
                -1
            } else {
                unsafe { safe_read_usize(event_man + CS_EVENT_MAN_DEAD_RESET_10_OFFSET) }
                    .filter(|&s| s > 0x10000)
                    .and_then(|state| unsafe {
                        safe_read_i32(state + CS_EVENT_DEAD_RESET_STATE_8_OFFSET)
                    })
                    .unwrap_or(-1)
            }
        };
        append_autoload_debug(format_args!(
            "MMS-CLEANUP: child(mms)=0x{this:x} leaving STEP_MoveMap -> Cleanup; warp={} b7c={} b7d={} rt5d={rt5d} force={force} session_proto={session_proto}(WaitReload={SESSION_PROTOCOL_STATE_WAIT_RELOAD}) dead_reset={dead_reset}(ending={DEAD_RESET_STATE_ENDING}) -- what drove the advance (compare to the lock where the incoming child never reaches here)",
            rd(GAME_MAN_WARP_REQUESTED_10_OFFSET),
            rd(GAME_MAN_ENDING_FLAG_B7C_OFFSET),
            rd(GAME_MAN_ENDING_FLAG_B7D_OFFSET)
        ));
    }
    unsafe { mms_call_original(&MMS_CHILD_CLEANUP_ORIG, this, b, c, d) }
}

/// STEP_MoveMap_Init, 2.7.2.0 RVA. Creates the child.
const MMS_STEP_INIT_RVA: u32 = 0xaed8f0;
/// STEP_MoveMap_Finish, 2.7.2.0 RVA. Load complete. (Numerically equal to 1.16.2
/// `REQUEST_SUBMIT_RVA`; unrelated.)
const MMS_STEP_FINISH_RVA: u32 = 0xaed820;
pub(crate) use er_telemetry_core::counters::MMS_STEP_FINISH_ORIG;
pub(crate) use er_telemetry_core::counters::MMS_STEP_INIT_ORIG;

/// Pass-through: call the chained original (union trampoline) with the received ABI. The step
/// executors are `fn(InGameStep*, FD4TaskData*)`; the union passes 4 regs and the callee ignores
/// the extra two, so forwarding all four is ABI-safe. Returns the original's value (void executors
/// leave rax undefined; the pump ignores it).
unsafe fn mms_call_original(orig: &AtomicUsize, a: usize, b: usize, c: usize, d: usize) -> usize {
    let original = orig.load(Ordering::SeqCst);
    if original == 0 {
        return 0;
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(original) };
    unsafe { f(a, b, c, d) }
}

/// STEP_MoveMap_Init (InGameStep step 6): the MoveMapStep child is (re)created + RegisterStepTask'd
/// here. Edge semaphore: increments per world load. Logs only while an own-menu switch is active
/// (BOOT_VIEW_OWN_MENU_LOAD_ACTIVE) so normal-play map moves don't spam.
pub(crate) unsafe extern "system" fn mms_step_init_hook(
    this: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    // Report the destination block this init consumes; do not supply one. `STEP_MoveMap_Init`
    // reads `GameMan+0x14` into the MoveMapStep's `mapId` (+0xdc) and clears it, and the slot
    // deserialize `DESERIALIZE_SLOT_RVA` (0x14067c590; 1.16.2 `FUN_14067b290`) already ends with
    // `SetMoveMapStepBlockId(GameMan+0xc30)` and `warpRequested = true`. 0xffffffff at an init that
    // should load a picked slot means the deserialize did not run or something cleared it.
    crate::own_load::report_destination_block_at_init();
    let ret = unsafe { mms_call_original(&MMS_STEP_INIT_ORIG, this, b, c, d) };
    let n = SWITCH_ORACLE_MMS_INIT_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0 {
        let mms = unsafe { safe_read_usize(this + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) }.unwrap_or(0);
        append_autoload_debug(format_args!(
            "MMS-INIT #{n}: InGameStep=0x{this:x} child(mms)=0x{mms:x} -- MoveMapStep child created+registered (step 6)"
        ));
    }
    // On a reload of the same save the destination block's world-res load-state is never created,
    // so STEP_WorldResWait (child step 3) stalls with blk_ls=0; a reactive rebuild at the stall AVs
    // (ResetAreaResLists mid-stream). This instruments the ProcessMsbLoadLists arguments on a reload.
    unsafe { step3_init_worldres_rebuild(this) };
    ret
}

pub(crate) use er_telemetry_core::counters::POPULATE_BLOCKS_LISTS_ORIG;

/// Log the input MSB-list block count `*(rdx+0x10)` each time PopulateLists' source-builder runs,
/// tagged with IN_WORLD (load 1 = false). A count of 0 builds no +0xce0 block-res. Read-only.
/// `this` (rcx) = builder receiver, `list` (rdx) = the input MSB block list.
pub(crate) unsafe extern "system" fn populate_blocks_lists_hook(
    this: usize,
    list: usize,
    c: usize,
    d: usize,
) -> usize {
    let in_world = IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES;
    let count = if list > 0x10000 {
        unsafe { safe_read_i32(list + POPULATE_BLOCKS_LIST_INPUT_COUNT_10_OFFSET) }.unwrap_or(-1)
    } else {
        -2
    };
    let n = POPULATE_BLOCKS_LISTS_CALLS.fetch_add(1, Ordering::SeqCst) + 1;
    // Every call during an own-menu load, plus the first 40 always (covers load 1).
    if BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0 || n <= 40 {
        append_autoload_debug(format_args!(
            "POPULATE-BLOCKS #{n}: input_block_count={count} in_world={in_world} this=0x{this:x} list=0x{list:x} -- (count==0 => builds NO +0xce0 block-res; the WORLD RES WAIT root)"
        ));
    }
    unsafe { mms_call_original(&POPULATE_BLOCKS_LISTS_ORIG, this, list, c, d) }
}
pub(crate) use er_telemetry_core::counters::POPULATE_BLOCKS_LISTS_CALLS;

pub(crate) use er_telemetry_core::counters::WORLDRES_ENTRY_CTOR_1C_HITS;
pub(crate) use er_telemetry_core::counters::WORLDRES_ENTRY_CTOR_ORIG;

/// The load-state entry constructor. `entry`=rcx, `desc`=rdx (descriptor node whose first dword is
/// the BlockId key written to entry+0x8). Logs entries created for area-0x1c blocks, tagged with
/// IN_WORLD, to show whether the 0x1c000000 entry is re-created on the reload.
pub(crate) unsafe extern "system" fn worldres_entry_ctor_hook(
    entry: usize,
    desc: usize,
    c: usize,
    d: usize,
) -> usize {
    let block_id = if desc > 0x10000 {
        unsafe { safe_read_i32(desc) }.unwrap_or(-1) as u32
    } else {
        0
    };
    if (block_id >> 24) == 0x1c {
        let in_world = IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES;
        let n = WORLDRES_ENTRY_CTOR_1C_HITS.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "WORLDRES-ENTRY-CTOR #{n}: block_id=0x{block_id:x} entry=0x{entry:x} in_world={in_world} -- load-state entry CREATED for area 0x1c (absent on load 2 == the stall root)"
        ));
    }
    unsafe { mms_call_original(&WORLDRES_ENTRY_CTOR_ORIG, entry, desc, c, d) }
}

pub(crate) use er_telemetry_core::counters::WORLDRES_BLOCKRES_GETTER_ORIG;
pub(crate) use er_telemetry_core::counters::WORLDRES_GETTER_LAST_1C;
// One-shot dump of the stalled 0x1c block's two FD4FileCaps at the first resident-null stall
// (status 0x04, data +0x90 null): refcount +0x58 (would one release evict?), +0x8c resident bit,
// +0x78 read-job, +0x80 pending. `er-quickload-blockres-stalecap-fix-DISABLE.txt` in the game dir
// disables the corrective action for a pristine reading.
pub(crate) use er_telemetry_core::counters::WORLDRES_CAPSTATE_DUMPED;

pub(crate) use er_telemetry_core::counters::BLOCKRES_PHASE2_ORIG;
// Retry accounting is per block-res: BLOCKRES_STALECAP_LAST_BRES pins the block being retried, and a
// different block resets the counter, so one exhausted block cannot starve later loads.
pub(crate) use er_telemetry_core::counters::BLOCKRES_STALECAP_LAST_BRES;
pub(crate) use er_telemetry_core::counters::BLOCKRES_STALECAP_LAST_DEAD_CAP;
pub(crate) use er_telemetry_core::counters::BLOCKRES_STALECAP_RETRIES;
pub(crate) use er_telemetry_core::counters::BLOCKRES_STALECAP_UNRECOVERABLE;
// One attempt. The 2026-07-30 msb-parse capture: the re-enqueue works (the sole `msbResCap` writer
// fired once per re-issue, 33 times, each with a fresh `FD4FileLoadProcess`), and every read returned
// zero bytes for `mapstudio_dlc2:/m28_00_00_00.msb` and its `_99` sibling. The failure is
// deterministic, so a condition that survives one re-issue is reported as unrecoverable.
const BLOCKRES_STALECAP_MAX_RETRIES: usize = 1;

// On by default. The marker `er-quickload-blockres-stalecap-fix-DISABLE.txt` in the game dir makes
// the corrective action inert so the pristine stall can be observed. The hook's scope
// (IN_WORLD_REACHED==yes + the exact stuck condition) leaves the first autoload and normal play alone.
pub(crate) fn blockres_stalecap_fix_enabled() -> bool {
    !game_directory_path()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("er-quickload-blockres-stalecap-fix-DISABLE.txt")
        .exists()
}

/// The WorldBlockRes phase-2 handler parks at phase 2 on the reload when the primary file cap reports
/// loaded (status 0x04) but its data ptr +0x90 is null. After the original runs, on a later load only
/// (IN_WORLD_REACHED==yes), re-enqueue the stale cap on its CSFile load queue so the read is re-issued
/// and `+0x90` re-attaches. The block phase is not touched. `bres`=rcx (block-res).
pub(crate) unsafe extern "system" fn blockres_phase2_hook(
    bres: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let ret = unsafe { mms_call_original(&BLOCKRES_PHASE2_ORIG, bres, b, c, d) };
    if !blockres_stalecap_fix_enabled()
        || IN_WORLD_REACHED.load(Ordering::SeqCst) != IN_WORLD_REACHED_YES
        || bres <= 0x10000
    {
        return ret;
    }
    let phase = unsafe { safe_read_u8(bres + BLOCKRES_PHASE_35_OFFSET) }.unwrap_or(0xff);
    let gate = unsafe { safe_read_u8(bres + BLOCKRES_GATE_2F_OFFSET) }.unwrap_or(0);
    if phase != 2 || gate == 0 {
        return ret;
    }
    let fc = unsafe { safe_read_usize(bres + BLOCKRES_PRIMARY_FILECAP_40_OFFSET) }.unwrap_or(0);
    if fc <= 0x10000 {
        return ret;
    }
    let status = unsafe { safe_read_u8(fc + FILECAP_STATUS_88_OFFSET) }
        .map(|v| v as i32)
        .unwrap_or(-1);
    let data = unsafe { safe_read_usize(fc + FILECAP_DATA_90_OFFSET) }.unwrap_or(0);
    // World teardown frees the cap's content child but leaves the parent cap registered in CSFile's
    // name map with status 0x04, so the reload's find-or-insert (1.16.2 0x142651bb0) refcount-bumps
    // the stale cap and reads nothing. RE (2026-07-17): loading is enqueue-driven and nothing polls a
    // registered cap's status, so clearing +0x88 or the block phase alone does not re-issue; putting
    // the cap back on its CSFile load queue does, and the original handler then advances 2->3.
    if status == FILECAP_STATUS_LOADED && data == 0 {
        if BLOCKRES_STALECAP_LAST_BRES.swap(bres, Ordering::SeqCst) != bres {
            BLOCKRES_STALECAP_RETRIES.store(0, Ordering::SeqCst);
        }
        let n = BLOCKRES_STALECAP_RETRIES.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= BLOCKRES_STALECAP_MAX_RETRIES {
            // Both caps (+0x40, +0x48): the handler requires both status==4 and advances when the
            // primary's +0x90 re-attaches.
            let mut issued = 0u32;
            for coff in [
                BLOCKRES_PRIMARY_FILECAP_40_OFFSET,
                BLOCKRES_SECOND_FILECAP_48_OFFSET,
            ] {
                if let Some(cap) = unsafe { safe_read_usize(bres + coff) }.filter(|&v| v > 0x10000)
                {
                    let cs = unsafe { safe_read_u8(cap + FILECAP_STATUS_88_OFFSET) }
                        .map(|v| v as i32)
                        .unwrap_or(-1);
                    let cd = unsafe { safe_read_usize(cap + FILECAP_DATA_90_OFFSET) }.unwrap_or(0);
                    if cs == FILECAP_STATUS_LOADED
                        && cd == 0
                        && unsafe { blockres_reissue_filecap(cap) }
                    {
                        issued += 1;
                    }
                }
            }
            append_autoload_debug(format_args!(
                "BLOCKRES-STALECAP-FIX #{n}: block-res=0x{bres:x} primary-cap=0x{fc:x} status=0x04 data=null -> re-enqueued {issued} stale file cap(s) onto the CSFile load queue (native 0x{CSFILE_ENQUEUE_RVA:x}) to re-attach +0x90"
            ));
        } else if n == BLOCKRES_STALECAP_MAX_RETRIES + 1 {
            // The re-issued read returned nothing; the phase-2 handler has no timeout. Report once.
            BLOCKRES_STALECAP_UNRECOVERABLE.fetch_add(1, Ordering::SeqCst);
            BLOCKRES_STALECAP_LAST_DEAD_CAP.store(fc, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "BLOCKRES-STALECAP-UNRECOVERABLE: block-res=0x{bres:x} cap=0x{fc:x} status=0x04 data=null AFTER one native re-enqueue -- the read returned no bytes, so the map archive backing this file is not mounted for this load. Not retrying: the phase-2 handler has no timeout and will wait forever, so this needs the archive re-mounted (map-mount guard), not another read."
            ));
        }
    }
    ret
}

/// Re-issue the FD4 read for a resident-but-dataless file cap by putting it back on its CSFile load
/// queue as the game's new-insert path does (1.16.2 0x142651c42 in 0x142651bb0); the cap keeps its
/// name-map identity, so the read re-attaches +0x90. Every derived pointer is validated first; returns
/// true iff the enqueue was issued. See CSFILE_* / FILECAP_QUEUEFLAGS_89_OFFSET in
/// crates/er-title-flow/src/constants_return_title.rs.
unsafe fn blockres_reissue_filecap(cap: usize) -> bool {
    if cap <= 0x10000 {
        return false;
    }
    let Ok(singleton_addr) = game_rva(CSFILE_SINGLETON_RVA) else {
        return false;
    };
    let Some(singleton) = (unsafe { safe_read_usize(singleton_addr) }).filter(|&v| v > 0x10000)
    else {
        return false;
    };
    let Some(holder) =
        (unsafe { safe_read_usize(singleton + CSFILE_HOLDER_8_OFFSET) }).filter(|&v| v > 0x10000)
    else {
        return false;
    };
    let idx = (unsafe { safe_read_u8(cap + FILECAP_QUEUEFLAGS_89_OFFSET) }.unwrap_or(0) >> 2) & 7;
    let queue_slot = holder + CSFILE_QUEUE_ARRAY_E0_OFFSET + (idx as usize) * 8;
    let Some(queue) = (unsafe { safe_read_usize(queue_slot) }).filter(|&v| v > 0x10000) else {
        return false;
    };
    let Ok(enqueue_addr) = game_rva(CSFILE_ENQUEUE_RVA) else {
        return false;
    };
    // Clear the stale "loaded" status so the per-frame update loop (1.16.2 0x1426525a0) will select this cap
    // (it picks only status==0 queue entries), then hand it to the enqueue primitive (rcx=queue,rdx=cap).
    unsafe { *((cap + FILECAP_STATUS_88_OFFSET) as *mut u8) = 0 };
    let enqueue: unsafe extern "system" fn(usize, usize) =
        unsafe { core::mem::transmute(enqueue_addr) };
    unsafe { enqueue(queue, cap) };
    true
}

/// The WorldResWait block-res getter, with its search key. `area_res`=rcx (WorldAreaRes),
/// `key_ptr`=rdx (int* BlockId). For area-0x1c keys, logs on change whether the 0x1c000000 entry is
/// found and its +0x2d(ready)/+0x35(phase):
///   found=0                -> not in this area's +0xce0 (key miss / wrong area);
///   found=1, 2d==0/35!=0xa -> found, but the block load never completes.
/// Read-only.
pub(crate) unsafe extern "system" fn worldres_blockres_getter_hook(
    area_res: usize,
    key_ptr: usize,
    c: usize,
    d: usize,
) -> usize {
    let ret = unsafe { mms_call_original(&WORLDRES_BLOCKRES_GETTER_ORIG, area_res, key_ptr, c, d) };
    let key = if key_ptr > 0x10000 {
        unsafe { safe_read_i32(key_ptr) }.unwrap_or(-1) as u32
    } else {
        0
    };
    if (key >> 24) == 0x1c {
        let count = if area_res > 0x10000 {
            unsafe { safe_read_i32(area_res + 0xcd8) }.unwrap_or(-1)
        } else {
            -1
        };
        // Phase-2->3 gate inputs (1.16.1 dump FUN_1406158d0): gate byte +0x2f; FD4FileCaps at +0x40
        // (blockres[8]) and +0x48 (blockres[9]); per cap +0x88 load-status (0x04=loaded), +0x90 data.
        let (d2d, d35, g2f, fc8, fc8_88, fc8_90, fc9, fc9_88) = if ret > 0x10000 {
            let fc8 = unsafe { safe_read_usize(ret + 0x40) }.unwrap_or(0);
            let fc9 = unsafe { safe_read_usize(ret + 0x48) }.unwrap_or(0);
            (
                unsafe { safe_read_u8(ret + 0x2d) }
                    .map(|v| v as i32)
                    .unwrap_or(-1),
                unsafe { safe_read_u8(ret + 0x35) }
                    .map(|v| v as i32)
                    .unwrap_or(-1),
                unsafe { safe_read_u8(ret + 0x2f) }
                    .map(|v| v as i32)
                    .unwrap_or(-1),
                fc8,
                if fc8 > 0x10000 {
                    unsafe { safe_read_u8(fc8 + 0x88) }
                        .map(|v| v as i32)
                        .unwrap_or(-1)
                } else {
                    -1
                },
                if fc8 > 0x10000 {
                    unsafe { safe_read_usize(fc8 + 0x90) }.unwrap_or(0)
                } else {
                    0
                },
                fc9,
                if fc9 > 0x10000 {
                    unsafe { safe_read_u8(fc9 + 0x88) }
                        .map(|v| v as i32)
                        .unwrap_or(-1)
                } else {
                    -1
                },
            )
        } else {
            (-1, -1, -1, 0, -1, 0, 0, -1)
        };
        let found = usize::from(ret != 0);
        let packed = found
            | ((d2d as u32 as usize & 0xff) << 1)
            | ((d35 as u32 as usize & 0xff) << 9)
            | ((g2f as u32 as usize & 0x3) << 17)
            | (usize::from(fc8_90 != 0) << 19)
            | ((fc8_88 as u32 as usize & 0xff) << 20);
        if WORLDRES_GETTER_LAST_1C.swap(packed, Ordering::Relaxed) != packed {
            let in_world = IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES;
            append_autoload_debug(format_args!(
                "WORLDRES-GETTER 0x1c: key=0x{key:x} count={count} found={found} ret=0x{ret:x} +0x2d(ready)={d2d} +0x35(phase)={d35} +0x2f(gate)={g2f} fc8=0x{fc8:x} fc8_88(status)={fc8_88} fc8_90(data)=0x{fc8_90:x} fc9=0x{fc9:x} fc9_88={fc9_88} in_world={in_world} -- phase-2 stalls if gate set + status 0x04 but data +0x90 null"
            ));
        }
        // One-shot cap refcount (+0x58) and flag dump at the resident-null stall. Gated on
        // IN_WORLD_REACHED==yes: load 1 passes through the same (phase 2, status 4, data 0) transient
        // before its data attaches.
        if found == 1
            && d35 == 2
            && fc8_88 == FILECAP_STATUS_LOADED
            && fc8_90 == 0
            && IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES
            && WORLDRES_CAPSTATE_DUMPED.swap(1, Ordering::SeqCst) == 0
        {
            for (tag, cap) in [("fc8(+0x40)", fc8), ("fc9(+0x48)", fc9)] {
                if cap <= 0x10000 {
                    continue;
                }
                let rc58 = unsafe { safe_read_i32(cap + 0x58) }.unwrap_or(-1);
                let r5c = unsafe { safe_read_i32(cap + 0x5c) }.unwrap_or(-1);
                let s88 = unsafe { safe_read_u8(cap + 0x88) }
                    .map(|v| v as i32)
                    .unwrap_or(-1);
                let f89 = unsafe { safe_read_u8(cap + 0x89) }
                    .map(|v| v as i32)
                    .unwrap_or(-1);
                let f8a = unsafe { safe_read_u8(cap + 0x8a) }
                    .map(|v| v as i32)
                    .unwrap_or(-1);
                let w8c = unsafe { safe_read_i32(cap + 0x8c) }.unwrap_or(-1);
                let job78 = unsafe { safe_read_usize(cap + 0x78) }.unwrap_or(0);
                let pend80 = unsafe { safe_read_usize(cap + 0x80) }.unwrap_or(0);
                let data90 = unsafe { safe_read_usize(cap + 0x90) }.unwrap_or(0);
                let name = read_fd4filecap_name(cap);
                append_autoload_debug(format_args!(
                    "CAPSTATE-DUMP {tag} cap=0x{cap:x} name='{name}': refcount+0x58={rc58} +0x5c={r5c} status+0x88={s88} qflags+0x89=0x{f89:x} +0x8a=0x{f8a:x} +0x8c=0x{w8c:x} readjob+0x78=0x{job78:x} pending+0x80=0x{pend80:x} data+0x90=0x{data90:x} -- refcount is the leak-count semaphore (1 => single release evicts); name is the map file whose read yields empty on load 2"
                ));
            }
            // Resource-repository gate byte (0 => repo fast-path off: NameLookup returns null and
            // AddDefaultFileLoadProcess skips the repo attach) and the FD4 subsystem singletons
            // (repo, CSEblFileManager + its lazy slot, CSFile); 2.7.2.0 data rvas. gate==1 with a live
            // EBL manager points at an EBL unmount (0x1401efc00 reads empty).
            const REPO_GATE_BYTE_RVA: u32 = 0x04863d1c;
            const REPO_SINGLETON_RVA: u32 = 0x04864218;
            const CSEBL_FILE_MANAGER_RVA: u32 = 0x03d620f8;
            const CSEBL_FILE_MANAGER_LAZY_RVA: u32 = 0x03d62108;
            let g = |rva: u32| game_rva(rva).ok();
            let repo_gate = g(REPO_GATE_BYTE_RVA)
                .and_then(|a| unsafe { safe_read_u8(a) })
                .map(|v| v as i32)
                .unwrap_or(-1);
            let repo_singleton = g(REPO_SINGLETON_RVA)
                .and_then(|a| unsafe { safe_read_usize(a) })
                .unwrap_or(0);
            let ebl_mgr = g(CSEBL_FILE_MANAGER_RVA)
                .and_then(|a| unsafe { safe_read_usize(a) })
                .unwrap_or(0);
            let ebl_mgr_lazy = g(CSEBL_FILE_MANAGER_LAZY_RVA)
                .and_then(|a| unsafe { safe_read_usize(a) })
                .unwrap_or(0);
            let csfile = g(CSFILE_SINGLETON_RVA)
                .and_then(|a| unsafe { safe_read_usize(a) })
                .unwrap_or(0);
            append_autoload_debug(format_args!(
                "CAPSTATE-SUBSYS: repo_gate(*rva 0x{REPO_GATE_BYTE_RVA:x})={repo_gate} repo_singleton=0x{repo_singleton:x} csebl_mgr=0x{ebl_mgr:x} csebl_lazy=0x{ebl_mgr_lazy:x} csfile=0x{csfile:x} -- gate==0 => repo-path loss; gate==1 + live mgr => EBL unmount (read yields empty)"
            ));
            // Census only with the fix disabled: its done line triggers the monitor's teardown.
            if !blockres_stalecap_fix_enabled() {
                run_ebl_mount_census("getter");
            }
        }
    }
    ret
}

pub(crate) use er_telemetry_core::counters::EBL_CENSUS_DONE;

/// EBL mount census: one-shot read-only walk of the mounted-archive registry
/// `R = *(EBL_REGISTRY_GLOBAL_RVA)`, `[R+0x90 .. R+0x98)` stride 0x40. Lock-free (the world is parked
/// at the stall), every pointer validated. Emits `EBL-MOUNT-CENSUS DONE` (the monitor tears down 1s
/// after it). Callable from any stall path, e.g. the switch-oracle mms_step=3 tick.
///
/// Layout (Ghidra 1.16.2): `GetFileDeviceManager` returns `DLFileDeviceManager*` with `virtualRoots` @
/// `+0x48`, `bnd4FileEntries: BND4MountVector` @ `+0x88` (start `+0x90`, end `+0x98`) and `mutex` @
/// `+0xB8`. Each `DLFileDeviceManagerBNDMount` is `0x40` bytes: `name: DLString<wchar_t>` @ `+0x00`
/// (allocator, then the MSVC `wstring` body at `+0x08`) and `fileDevice: DlFileDevice*` @ `+0x30`
/// (the `archive=0x..` column).
///
/// Until 2026-08-30 `EBL_REGISTRY_GLOBAL_RVA` pointed outside the image, so this always returned at
/// `registry null`; the walk has not run yet. The global is non-null mid-reload.
pub(crate) fn run_ebl_mount_census(src: &str) {
    if EBL_CENSUS_DONE.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    let Some(reg) = game_rva(EBL_REGISTRY_GLOBAL_RVA)
        .ok()
        .and_then(|a| unsafe { safe_read_usize(a) })
        .filter(|&v| v > 0x10000)
    else {
        append_autoload_debug(format_args!(
            "EBL-MOUNT-CENSUS DONE: registry null (src={src}) -- could not census"
        ));
        return;
    };
    let first = unsafe { safe_read_usize(reg + 0x90) }.unwrap_or(0);
    let last = unsafe { safe_read_usize(reg + 0x98) }.unwrap_or(0);
    let count = if last > first && first > 0x10000 && (last - first) % 0x40 == 0 {
        (last - first) / 0x40
    } else {
        0
    };
    append_autoload_debug(format_args!(
        "EBL-MOUNT-CENSUS (src={src}): registry=0x{reg:x} entries={count} first=0x{first:x} last=0x{last:x} -- mounted archive names (m28 = area 0x1c player-map):"
    ));
    let mut m28_hits = 0u32;
    for i in 0..count.min(256) {
        let entry = first + i * 0x40;
        let name = read_msvc_wstring_ascii(entry + 0x8);
        let archive = unsafe { safe_read_usize(entry + 0x30) }.unwrap_or(0);
        if name.contains("m28") || name.contains("28_") {
            m28_hits += 1;
        }
        append_autoload_debug(format_args!(
            "  EBL-ARCH[{i}]: name='{name}' archive=0x{archive:x}"
        ));
    }
    append_autoload_debug(format_args!(
        "EBL-MOUNT-CENSUS DONE: m28_hits={m28_hits} of {count} entries (src={src}) -- 0 => m28 archive NOT mounted on load 2 (mount-skip root)"
    ));
}

pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_DET_LOGS_L1;
pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_DET_LOGS_L2;
pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_DETECTOR_ORIG;

/// Read-only instrument of the map-mount change-detector 0x14082ea50 (rcx=controller, rdx=descriptor;
/// al=1 changed -> mount runs, al=0 unchanged -> mount skipped). Logs controller id/bits (+0x120 id,
/// +0x128/+0x130/+0x131/+0x132/+0x133 bits), descriptor id/bits (+0x08 id, +0x04 bits) and al, with a
/// separate log budget per load phase.
pub(crate) unsafe extern "system" fn mount_guard_detector_hook(
    controller: usize,
    descriptor: usize,
    c: usize,
    d: usize,
) -> usize {
    let ret =
        unsafe { mms_call_original(&MOUNT_GUARD_DETECTOR_ORIG, controller, descriptor, c, d) };
    let in_world = IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES;
    let n = if in_world {
        MOUNT_GUARD_DET_LOGS_L2.fetch_add(1, Ordering::SeqCst) + 1
    } else {
        MOUNT_GUARD_DET_LOGS_L1.fetch_add(1, Ordering::SeqCst) + 1
    };
    let cap = if in_world { 300 } else { 60 };
    if n <= cap && controller > 0x10000 && descriptor > 0x10000 {
        let cid = unsafe { safe_read_usize(controller + 0x120) }.unwrap_or(0);
        let c128 = unsafe { safe_read_u8(controller + 0x128) }
            .map(|v| v as i32)
            .unwrap_or(-1);
        let c130 = unsafe { safe_read_u8(controller + 0x130) }
            .map(|v| v as i32)
            .unwrap_or(-1);
        let c132 = unsafe { safe_read_u8(controller + 0x132) }
            .map(|v| v as i32)
            .unwrap_or(-1);
        let did = unsafe { safe_read_usize(descriptor + 0x08) }.unwrap_or(0);
        let d04 = unsafe { safe_read_i32(descriptor + 0x04) }.unwrap_or(-1) as u32;
        append_autoload_debug(format_args!(
            "MOUNT-GUARD-DET[{}] #{n}: ctrl=0x{controller:x} c_id=0x{cid:x} c128={c128} c130={c130} c132={c132} desc=0x{descriptor:x} d_id=0x{did:x} d04=0x{d04:x} al={} in_world={in_world}",
            if in_world { "L2" } else { "L1" },
            ret & 0xff
        ));
    }
    ret
}

pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_DECLINE_LOGS;
pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_FLIP_COUNT;
pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_FLIP_LAST_TICK;
pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_TICK;
/// Decline-reason log budget: enough to cover a whole stall window without flooding.
const MOUNT_GUARD_DECLINE_LOG_CAP: usize = 40;
pub(crate) use er_telemetry_core::counters::MOUNT_GUARD_DECLINE_BOOT_LOGS;
/// Log budget for the expected boot-phase declines (proves the driver ticks).
const MOUNT_GUARD_DECLINE_BOOT_LOG_CAP: usize = 3;

/// True when `R = *(EBL_REGISTRY_GLOBAL_RVA)` is null or unreadable. Gates the guard-flip, so it stops
/// once the map mounts.
///
/// The `false` branch has never run: until 2026-08-30 the constant was `0x84864a8`, outside the image
/// (see the alias's doc in `er-title-flow`), and `game_rva` passes such an address through, so the read
/// failed and folded into `is_none()`. The registry is non-null mid-reload in reality: the same global,
/// via `DL_FILE_DEVICE_MANAGER_SINGLETON_RVA`, is what `dlc_roots_self_heal` walks to find
/// `mapstudio_dlc2` among ~100 entries.
pub(crate) fn ebl_registry_is_null() -> bool {
    game_rva(EBL_REGISTRY_GLOBAL_RVA)
        .ok()
        .and_then(|a| unsafe { safe_read_usize(a) })
        .filter(|&v| v > 0x10000)
        .is_none()
}

/// RE 2026-07-17: clobber the map-mount guard's cached descriptor so the change-detector 0x14082ea50
/// sees "changed" on its next check and enqueues the map-mount MenuJob (mount + bind) on the warm reload,
/// repopulating the block cap's +0x90. `desc = *(*(MOUNT_GUARD_STATE_ROOT_RVA)+0x60)+0x1200`; write id
/// (+0x08)=0 and clear bits (+0x04 &= ~0x79). One clobber -> exactly one extra mount (the detector
/// re-syncs the descriptor on the changed path). Every pointer validated; returns (written, old_id,
/// old_bits) for the log. No detour of the load-critical orchestrator 0x82f090.
pub(crate) fn force_map_mount_guard_flip() -> (bool, u64, u32) {
    let Ok(root_addr) = game_rva(MOUNT_GUARD_STATE_ROOT_RVA) else {
        return (false, 0, 0);
    };
    let Some(root) = (unsafe { safe_read_usize(root_addr) }).filter(|&v| v > 0x10000) else {
        return (false, 0, 0);
    };
    let Some(singleton) =
        (unsafe { safe_read_usize(root + MOUNT_GUARD_SINGLETON_OFFSET) }).filter(|&v| v > 0x10000)
    else {
        return (false, 0, 0);
    };
    let desc = singleton + MOUNT_GUARD_DESCRIPTOR_OFFSET;
    let old_id = unsafe { safe_read_usize(desc + MOUNT_GUARD_DESC_ID_OFFSET) }.unwrap_or(0) as u64;
    let old_bits =
        unsafe { safe_read_i32(desc + MOUNT_GUARD_DESC_BITS_OFFSET) }.unwrap_or(0) as u32;
    unsafe {
        *((desc + MOUNT_GUARD_DESC_ID_OFFSET) as *mut u64) = 0;
        *((desc + MOUNT_GUARD_DESC_BITS_OFFSET) as *mut u32) =
            old_bits & !MOUNT_GUARD_DESC_BITS_CLEAR_MASK;
    }
    (true, old_id, old_bits)
}

/// Per-tick driver for the map-mount guard-flip fix, called from the recurring autoload oracle. On a
/// second load (`in_world`) that is loading (`mms_step >= 0`) but not yet stable (`sf == 0`) and whose map
/// is not mounted (registry null), flip the guard on an oracle-tick cooldown (so the detector's re-sync
/// yields at most a mount every ~cooldown ticks), bounded, self-limiting once the map mounts (R non-null).
pub(crate) fn map_mount_guard_flip_tick(in_world: bool, mms_step: i32, sf: i64) {
    const COOLDOWN_TICKS: usize = 20;
    const MAX_FLIPS: usize = 60;
    let tick = MOUNT_GUARD_TICK.fetch_add(1, Ordering::SeqCst) + 1;
    // Name the first failing condition (a 2026-07-30 stall froze at phase 2 with no flip line). The
    // registry arm has never evaluated false before 2026-08-30 (see `ebl_registry_is_null`). A
    // `force_map_mount_guard_flip()` returning `ok == false` logs nothing.
    let decline = if !blockres_stalecap_fix_enabled() {
        Some("kill-switch file present")
    } else if !in_world {
        Some("not in_world (first autoload is never touched)")
    } else if mms_step < 0 {
        Some("mms_step < 0 (not loading)")
    } else if sf != 0 {
        Some("stable_frames != 0 (load already settled)")
    } else if !ebl_registry_is_null() {
        Some(
            "EBL registry NON-NULL -- some archive is mounted, so this gate says 'map is mounted' even though the block's own archive may not be",
        )
    } else {
        None
    };
    if let Some(reason) = decline {
        // Separate budgets: expected boot-phase `!in_world` declines would otherwise use up the log
        // budget long before a reload stall.
        let boot_phase = !in_world;
        let (n, cap) = if boot_phase {
            (
                MOUNT_GUARD_DECLINE_BOOT_LOGS.fetch_add(1, Ordering::SeqCst) + 1,
                MOUNT_GUARD_DECLINE_BOOT_LOG_CAP,
            )
        } else {
            (
                MOUNT_GUARD_DECLINE_LOGS.fetch_add(1, Ordering::SeqCst) + 1,
                MOUNT_GUARD_DECLINE_LOG_CAP,
            )
        };
        if n <= cap {
            append_autoload_debug(format_args!(
                "MAP-MOUNT-GUARD-DECLINED[{}] #{n}: {reason} (in_world={in_world} mms_step={mms_step} sf={sf})",
                if boot_phase { "boot" } else { "RELOAD" }
            ));
        }
        return;
    }
    let cnt = MOUNT_GUARD_FLIP_COUNT.load(Ordering::SeqCst);
    if cnt >= MAX_FLIPS {
        return;
    }
    let last = MOUNT_GUARD_FLIP_LAST_TICK.load(Ordering::SeqCst);
    if cnt != 0 && tick.saturating_sub(last) < COOLDOWN_TICKS {
        return;
    }
    let (ok, old_id, old_bits) = force_map_mount_guard_flip();
    if ok {
        let n = MOUNT_GUARD_FLIP_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
        MOUNT_GUARD_FLIP_LAST_TICK.store(tick, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "MAP-MOUNT-GUARD-FLIP #{n}: mms_step={mms_step} clobbered guard descriptor (old_id=0x{old_id:x} old_bits=0x{old_bits:x} -> id=0,bits&=~0x79) to force map mount+bind enqueue on the warm reload"
        ));
    }
}

/// FD4FileCap resource-name (`std::wstring`, MSVC SSO) offsets. RE (deobf `eldenring-deobf.bin`):
/// RequestDCX (1.16.2 0x142658a80, called by AddDefaultFileLoadProcess 1.16.2 0x142658c60 at 0x142658d57 with
/// rcx = the cap saved in r14) does `lea 0x18(%rcx),%rdx; cmpq $0x8,0x18(%rdx); jb .; mov (%rdx),%rdx`
/// -- i.e. the resource path is an MSVC `std::basic_string<wchar_t>` embedded at cap+0x18: `_Bx` (inline
/// buffer / heap ptr) at +0x18, `_Mysize` (length in wchars) at +0x28, `_Myres` (capacity) at +0x30.
/// Heap when capacity >= 8, inline buffer otherwise.
const FD4FILECAP_NAME_WSTRING_OFFSET: usize = 0x18;
const FD4FILECAP_NAME_SIZE_OFFSET: usize = 0x28;
const FD4FILECAP_NAME_CAPACITY_OFFSET: usize = 0x30;
/// MSVC wstring SSO capacity threshold: capacity >= this uses the heap pointer, else the inline buffer.
const MSVC_WSTRING_SSO_HEAP_THRESHOLD: usize = 8;

/// Best-effort read of a FD4FileCap's resource path (`std::wstring` at cap+0x18) as the printable
/// ASCII low byte of each wchar (non-printable -> '?').
fn read_fd4filecap_name(cap: usize) -> String {
    if cap <= 0x10000 {
        return String::new();
    }
    let size = unsafe { safe_read_usize(cap + FD4FILECAP_NAME_SIZE_OFFSET) }.unwrap_or(0);
    let cap_field = unsafe { safe_read_usize(cap + FD4FILECAP_NAME_CAPACITY_OFFSET) }.unwrap_or(0);
    if size == 0 || size > 260 {
        return String::new();
    }
    let data = if cap_field >= MSVC_WSTRING_SSO_HEAP_THRESHOLD {
        unsafe { safe_read_usize(cap + FD4FILECAP_NAME_WSTRING_OFFSET) }.unwrap_or(0)
    } else {
        cap + FD4FILECAP_NAME_WSTRING_OFFSET
    };
    if data <= 0x10000 {
        return String::new();
    }
    let mut s = String::new();
    for i in 0..size.min(200) {
        let unit = unsafe { safe_read_u16(data + i * 2) }.unwrap_or(0);
        if unit == 0 {
            break;
        }
        let low = (unit & 0xff) as u8;
        s.push(if (0x20..0x7f).contains(&low) && unit < 0x100 {
            low as char
        } else {
            '?'
        });
    }
    s
}

/// Read a generic MSVC `std::wstring` at `obj` as printable ASCII (low byte of each wchar). Layout:
/// data ptr/inline-buf at `obj+0x00`, `_Mysize` at `obj+0x10`, `_Myres`(cap) at `obj+0x18`; heap when
/// cap >= 8 else inline. Reads the EBL registry entry's archive name (`entry+0x08`); non-printable
/// -> '?'.
fn read_msvc_wstring_ascii(obj: usize) -> String {
    if obj <= 0x10000 {
        return String::new();
    }
    let size = unsafe { safe_read_usize(obj + 0x10) }.unwrap_or(0);
    let cap = unsafe { safe_read_usize(obj + 0x18) }.unwrap_or(0);
    if size == 0 || size > 260 {
        return String::new();
    }
    let data = if cap >= MSVC_WSTRING_SSO_HEAP_THRESHOLD {
        unsafe { safe_read_usize(obj) }.unwrap_or(0)
    } else {
        obj
    };
    if data <= 0x10000 {
        return String::new();
    }
    let mut s = String::new();
    for i in 0..size.min(200) {
        let unit = unsafe { safe_read_u16(data + i * 2) }.unwrap_or(0);
        if unit == 0 {
            break;
        }
        let low = (unit & 0xff) as u8;
        s.push(if (0x20..0x7f).contains(&low) && unit < 0x100 {
            low as char
        } else {
            '?'
        });
    }
    s
}

/// Read the loadlist virtual path (DLString wchar, ASCII low byte) at `InGameStep+0x210/0x220`: which
/// map the loadlist points at (the destination m28 vs a stale m60).
fn read_ingamestep_vpath(this: usize) -> (usize, usize, String) {
    let base = unsafe { safe_read_usize(this + INGAMESTEP_WORLDLOADLIST_VPATH_BASE_210_OFFSET) }
        .unwrap_or(0);
    let size = unsafe { safe_read_usize(this + INGAMESTEP_WORLDLOADLIST_VPATH_SIZE_220_OFFSET) }
        .unwrap_or(0);
    let mut s = String::new();
    if base > 0x10000 && size > 0 && size < 200 {
        for i in 0..size.min(72) {
            let byte = unsafe { safe_read_u8(base + i * 2) }.unwrap_or(0);
            if byte == 0 {
                break;
            }
            s.push(if (0x20..0x7f).contains(&byte) {
                byte as char
            } else {
                '?'
            });
        }
    }
    (base, size, s)
}

/// Init-point world-res probe, on a later load only (IN_WORLD_REACHED==yes). `this` = InGameStep.
/// Read-only: logs the arguments `_Common_Initialize` would pass to
/// ProcessMsbLoadLists(&worldInfoOwner @ this+0x250, fcap @ *(this+0x238), dlc02 @ *(this+0x240)).
unsafe fn step3_init_worldres_rebuild(this: usize) {
    if IN_WORLD_REACHED.load(Ordering::SeqCst) != IN_WORLD_REACHED_YES {
        return;
    }
    if this < 0x10000 {
        return;
    }
    let embed_worldio = this + INGAMESTEP_WORLDINFO_OWNER_EMBED_250_OFFSET;
    let fcap =
        unsafe { safe_read_usize(this + INGAMESTEP_LOADLISTLIST_FILECAP_238_OFFSET) }.unwrap_or(0);
    let dlc02 =
        unsafe { safe_read_usize(this + INGAMESTEP_LOADLISTLIST_DLC02_240_OFFSET) }.unwrap_or(0);
    let (vbase, vsize, vpath) = read_ingamestep_vpath(this);
    // Cross-check against the WorldInfoOwner via MoveMapStep->FieldArea->+0x10 (the switch oracle's).
    let mms = unsafe { safe_read_usize(this + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) }.unwrap_or(0);
    let fa = if mms > 0x10000 {
        unsafe { safe_read_usize(mms + MOVEMAPSTEP_WORLDRES_F0_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    let chain_wio = if fa > 0x10000 {
        unsafe { safe_read_usize(fa + WORLDRES_RESMGR_10_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    let cur_block = if fa > 0x10000 {
        unsafe { safe_read_i32(fa + FIELDAREA_CURRENT_BLOCK_ID_2C_OFFSET) }.unwrap_or(-1) as u32
    } else {
        u32::MAX
    };
    append_autoload_debug(format_args!(
        "STEP3-INIT-REBUILD probe: InGameStep=0x{this:x} embed_worldio(+0x250)=0x{embed_worldio:x} chain_worldio=0x{chain_wio:x} fcap(+0x238)=0x{fcap:x} dlc02(+0x240)=0x{dlc02:x} vpath(+0x210)=0x{vbase:x} vsize={vsize} vpath='{vpath}' cur_block=0x{cur_block:x} area=0x{:x}",
        (cur_block >> 24) & 0xff
    ));
}

/// STEP_MoveMap_Finish (InGameStep step 8): the MoveMap load completed. Edge semaphore -- its
/// absence while MMS-INIT fired is the 3rd-load softlock (child never finished, step 7 self-looped).
pub(crate) unsafe extern "system" fn mms_step_finish_hook(
    this: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let n = SWITCH_ORACLE_MMS_FINISH_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0 {
        append_autoload_debug(format_args!(
            "MMS-FINISH #{n}: InGameStep=0x{this:x} -- MoveMap load COMPLETE (step 8); requestCode now drains 1->0, world enters"
        ));
    }
    unsafe { mms_call_original(&MMS_STEP_FINISH_ORIG, this, b, c, d) }
}

/// Call whatever a union handler's `orig` slot holds, through the union's own shape.
///
/// The `orig` slot may hold the next union handler rather than the game trampoline
/// (`register_union_hook_resolved` chains them), so it must be called through the 4-argument
/// `UnionFn` (the `er_hook::register_shared_hook` safety contract). A game function taking fewer
/// arguments receives the caller's live registers verbatim. `scripts/check-union-hook-abi.py` keeps
/// narrower calls out.
pub(crate) unsafe fn call_union_original(
    original: &AtomicUsize,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let original = original.load(Ordering::SeqCst);
    if original == HOOK_ORIGINAL_UNSET {
        return 0;
    }
    let original: crate::mh::UnionFn = unsafe { std::mem::transmute(original) };
    unsafe { original(a, b, c, d) }
}

/// State snapshot for the b80 save-mount capture: GameMan load-phase fields plus the iodev
/// request-handle pair the poll keys on, logged at enter and leave of each hooked b80 function.
/// io18 && io20 set is the deserialize-ready signature.
pub(crate) fn b80_mount_trace_summary() -> String {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let Ok(base) = game_module_base() else {
        return "base_unresolved".to_owned();
    };
    let gm = game_man_ptr_or_null();
    let read_gm = |off: usize| {
        if gm != null {
            unsafe { *((gm + off) as *const i32) }
        } else {
            TITLE_STATE_OWNER_GONE
        }
    };
    let b80 = read_gm(GAME_MAN_SAVE_STATE_B80_OFFSET);
    let ac0 = read_gm(FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET);
    let c30 = read_gm(GAME_MAN_SAVED_MAP_C30_OFFSET);
    let b78 = read_gm(GAME_MAN_REQUESTED_SLOT_B78_OFFSET);
    let iodev = er_game_base::mem::read_global_ptr(base, IODEV_GLOBAL_RVA, "IODEV_GLOBAL_RVA");
    let read_io = |off: usize| {
        if iodev != null {
            unsafe { *((iodev + off) as *const usize) }
        } else {
            null
        }
    };
    let io10 = read_io(IODEV_INFLIGHT_10_OFFSET);
    let io18 = read_io(IODEV_REQHANDLE_18_OFFSET);
    let io20 = read_io(IODEV_REQHANDLE_20_OFFSET);
    format!(
        "b80={b80} ac0={ac0} c30=0x{c30:x} b78={b78} io10=0x{io10:x} io18=0x{io18:x} io20=0x{io20:x}"
    )
}

pub(crate) unsafe extern "system" fn b80_preview_initiator_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let slot = a as i32;
    append_continue_trace(format_args!(
        "b80_preview ENTER slot={slot} {}",
        b80_mount_trace_summary()
    ));
    let ret = unsafe { call_union_original(&B80_PREVIEW_INITIATOR_ORIG, a, b, c, d) } as i32;
    append_continue_trace(format_args!(
        "b80_preview LEAVE slot={slot} ret={ret} {}",
        b80_mount_trace_summary()
    ));
    ret as usize
}

pub(crate) unsafe extern "system" fn b80_loadsavedata_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let slot = a as i32;
    append_continue_trace(format_args!(
        "b80_loadsavedata ENTER slot={slot} {}",
        b80_mount_trace_summary()
    ));
    let ret = unsafe { call_union_original(&B80_LOAD_SAVE_DATA_INITIATOR_ORIG, a, b, c, d) } as i32;
    append_continue_trace(format_args!(
        "b80_loadsavedata LEAVE slot={slot} ret={ret} {}",
        b80_mount_trace_summary()
    ));
    ret as usize
}

pub(crate) unsafe extern "system" fn b80_fullload_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let slot = a as i32;
    append_continue_trace(format_args!(
        "b80_fullload_67c4a0 ENTER slot={slot} {}",
        b80_mount_trace_summary()
    ));
    let ret = unsafe { call_union_original(&B80_FULL_LOAD_INITIATOR_ORIG, a, b, c, d) } as i32;
    append_continue_trace(format_args!(
        "b80_fullload_67c4a0 LEAVE slot={slot} ret={ret} {}",
        b80_mount_trace_summary()
    ));
    ret as usize
}

pub(crate) unsafe extern "system" fn b80_poll_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let arg0 = a as u8;
    let arg1 = b as u8;
    append_continue_trace(format_args!(
        "b80_poll ENTER arg0={arg0} arg1={arg1} {}",
        b80_mount_trace_summary()
    ));
    let ret = unsafe { call_union_original(&B80_POLL_ORIG, a, b, c, d) } as i32;
    append_continue_trace(format_args!(
        "b80_poll LEAVE ret={ret} {}",
        b80_mount_trace_summary()
    ));
    ret as usize
}

pub(crate) unsafe extern "system" fn b80_dispatcher2_observe_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let this = a;
    if this != TITLE_OWNER_SCAN_START_ADDRESS {
        B80_NATIVE_DISPATCHER_OWNER.store(this, Ordering::SeqCst);
    }
    let count = B80_DISPATCHER2_OBSERVE_COUNT.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    let before = b80_mount_trace_summary();
    let ret = unsafe { call_union_original(&B80_DISPATCHER2_OBSERVE_ORIG, a, b, c, d) } as u8;
    if count < MENU_ITEM_UPDATE_LOG_MAX
        || before.contains("b80=1")
        || before.contains("b80=2")
        || before.contains("b80=3")
    {
        append_continue_trace(format_args!(
            "b80_dispatcher2_afd060 OBS this=0x{this:x} ret={ret} before{{{before}}} after{{{}}} {}",
            b80_mount_trace_summary(),
            trace_callers_summary()
        ));
    }
    ret as usize
}

pub(crate) unsafe extern "system" fn b80_deserialize_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let slot = a as i32;
    append_continue_trace(format_args!(
        "b80_deserialize ENTER slot={slot} {}",
        b80_mount_trace_summary()
    ));
    let ret = unsafe { call_union_original(&B80_DESERIALIZE_ORIG, a, b, c, d) } as i32;
    const B80_DESERIALIZE_SUCCESS_RET: i32 = 1;
    const C30_ZERO: i32 = 0;
    let gm = game_man_ptr_or_null();
    if ret == B80_DESERIALIZE_SUCCESS_RET && gm != TITLE_OWNER_SCAN_START_ADDRESS {
        let c30 = unsafe { *((gm + GAME_MAN_SAVED_MAP_C30_OFFSET) as *const i32) };
        let ac0 = unsafe { *((gm + FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET) as *const i32) };
        if c30 != GAME_MAN_C30_UNSET && c30 != C30_ZERO {
            OWN_STEPPER_MOUNT_C30.store(c30, Ordering::SeqCst);
            OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_FIRED_OK, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "b80_deserialize: latched native post-click deserialize success slot={slot} ac0={ac0} c30=0x{c30:x}"
            ));
        }
    }
    append_continue_trace(format_args!(
        "b80_deserialize LEAVE slot={slot} ret={ret} {}",
        b80_mount_trace_summary()
    ));
    ret as usize
}

pub(crate) unsafe extern "system" fn menu_continue_wrapper_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let this = a as *mut c_void;
    unsafe {
        append_menu_semaphore_trace(
            "menu_continue_wrapper",
            "ENTER",
            TRACE_MENU_CONTINUE_WRAPPER_RVA,
            TRACE_UNKNOWN_TABLE_RVA,
            this,
        )
    };
    let result = if MENU_CONTINUE_WRAPPER_ORIG.load(Ordering::SeqCst) == HOOK_ORIGINAL_UNSET {
        this
    } else {
        unsafe { call_union_original(&MENU_CONTINUE_WRAPPER_ORIG, a, b, c, d) as *mut c_void }
    };
    unsafe {
        append_menu_semaphore_trace(
            "menu_continue_wrapper",
            "LEAVE",
            TRACE_MENU_CONTINUE_WRAPPER_RVA,
            TRACE_UNKNOWN_TABLE_RVA,
            result,
        )
    };
    result as usize
}

pub(crate) unsafe extern "system" fn menu_new_or_load_wrapper_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let this = a as *mut c_void;
    unsafe {
        append_menu_semaphore_trace(
            "menu_new_or_load_wrapper",
            "ENTER",
            TRACE_MENU_NEW_OR_LOAD_WRAPPER_RVA,
            TRACE_UNKNOWN_TABLE_RVA,
            this,
        )
    };
    let result = if MENU_NEW_OR_LOAD_WRAPPER_ORIG.load(Ordering::SeqCst) == HOOK_ORIGINAL_UNSET {
        this
    } else {
        unsafe { call_union_original(&MENU_NEW_OR_LOAD_WRAPPER_ORIG, a, b, c, d) as *mut c_void }
    };
    unsafe {
        append_menu_semaphore_trace(
            "menu_new_or_load_wrapper",
            "LEAVE",
            TRACE_MENU_NEW_OR_LOAD_WRAPPER_RVA,
            TRACE_UNKNOWN_TABLE_RVA,
            result,
        )
    };
    result as usize
}

pub(crate) unsafe extern "system" fn menu_other_load_wrapper_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let this = a as *mut c_void;
    unsafe {
        append_menu_semaphore_trace(
            "menu_other_load_wrapper",
            "ENTER",
            TRACE_MENU_OTHER_LOAD_WRAPPER_RVA,
            TRACE_UNKNOWN_TABLE_RVA,
            this,
        )
    };
    let result = if MENU_OTHER_LOAD_WRAPPER_ORIG.load(Ordering::SeqCst) == HOOK_ORIGINAL_UNSET {
        this
    } else {
        unsafe { call_union_original(&MENU_OTHER_LOAD_WRAPPER_ORIG, a, b, c, d) as *mut c_void }
    };
    unsafe {
        append_menu_semaphore_trace(
            "menu_other_load_wrapper",
            "LEAVE",
            TRACE_MENU_OTHER_LOAD_WRAPPER_RVA,
            TRACE_UNKNOWN_TABLE_RVA,
            result,
        )
    };
    result as usize
}
