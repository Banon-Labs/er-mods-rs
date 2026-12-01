use super::*;
use er_game_base::fnv1a::{FNV1A64_OFFSET_BASIS, fnv1a64};

pub(crate) fn system_quit_list_slot_addr(list: usize, slot: usize) -> usize {
    list.wrapping_add((0usize.wrapping_sub(list)) & 7)
        .wrapping_add(slot * std::mem::size_of::<usize>())
}

// The System-window hide/restore lives in `er-quit-menu-core`; these wrappers supply the steps only
// a host with a character switch can perform.
use er_quit_menu_core::system_windows::{self, SystemWindowHooks};

pub(crate) use er_quit_menu_core::system_windows::{
    hide_real_system_windows as system_quit_hide_real_system_windows,
    note_profile_select_finalized as system_quit_note_profile_select_finalized,
};

/// Whether a character switch is mid-flight, which is what makes a restore the wrong move.
fn switch_in_flight() -> bool {
    SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst) != SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE
}

/// The switch's own restore-time work. Answers whether the return-title chain was submitted.
///
/// # Safety
///
/// Menu-pump context, the same one the restore runs in.
unsafe fn switch_restore(base: usize, source: &str) -> bool {
    // Cleared every frame of the switch, not only at the request: it can be re-set before the save
    // orchestrator polls. See `system_quit_clear_disable_save_menu`.
    unsafe { system_quit_clear_disable_save_menu(base, source) };
    unsafe { system_quit_log_save_gates(base, source) };
    let system_dialog = SYSTEM_QUIT_QUICKLOAD_RETURN_CHAIN_SYSTEM_DIALOG.load(Ordering::SeqCst);
    let submitted =
        unsafe { system_quit_submit_direct_return_title_chain(base, system_dialog, source) };
    SYSTEM_QUIT_SKIP_RESTORE_AFTER_QUICKLOAD_COUNT.fetch_add(1, Ordering::SeqCst);
    if submitted {
        SYSTEM_QUIT_QUICKLOAD_RETURN_CHAIN_SYSTEM_DIALOG.store(0, Ordering::SeqCst);
    }
    submitted
}

/// The product's full set: it owns the picker, the editor field targets and the switch.
fn product_hooks() -> SystemWindowHooks {
    SystemWindowHooks {
        save_picker_reset: Some(save_picker_reset),
        forget_profile_editor_field_targets: Some(|source| {
            super::forget_profile_editor_field_targets(source)
        }),
        switch_in_flight: Some(switch_in_flight),
        switch_restore: Some(switch_restore),
        save_swap_restore_profile_summary: Some(system_quit_save_swap_restore_profile_summary),
    }
}

/// # Safety
///
/// Menu-pump context.
pub(crate) unsafe fn system_quit_reset_profile_select_state(source: &str) {
    unsafe { system_windows::reset_profile_select_state(source, &product_hooks()) };
}

/// # Safety
///
/// Menu-pump context.
pub(crate) unsafe fn system_quit_restore_real_system_windows(base: usize, source: &str) {
    unsafe { system_windows::restore_real_system_windows(base, source, &product_hooks()) };
}

pub(crate) fn system_quit_read_wide_resource_name(ptr: usize) -> String {
    const MAX_UNITS: usize = 64;
    if ptr < 0x10000 {
        return String::new();
    }
    let mut units = Vec::new();
    for idx in 0..MAX_UNITS {
        let unit = unsafe { safe_read_u16(ptr + idx * 2) }.unwrap_or(0);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

/// Clear a stale `CSMenuMan->disableSaveMenu` (BOOL @ +0x13c) so the native quit-save can run during a
/// System->Quit switch. RE of the 1.16.1 dump (2026-07-16): the quit-save (GameMan `bc4` 1->2 pump
/// `FUN_14067b840`/`FUN_14067ba30`, and `ShouldSave`) aborts, clearing `saveRequested`, while this byte
/// is non-zero (`CanShowSaveMenu` returns it directly). A 2nd in-process switch inherits it set from
/// the prior switch's menu flow, so `bc4` freezes at 1 and the world never tears down. Returns the
/// pre-clear value (-1 if CSMenuMan is unavailable). Called only from switch-active paths.
pub(crate) unsafe fn system_quit_clear_disable_save_menu(base: usize, source: &str) -> i32 {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const HEAP_LO: usize = 0x10000;
    let cs_menu_man = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        ))
    }
    .unwrap_or(NULL);
    if cs_menu_man < HEAP_LO {
        return -1;
    }
    let dsm = (cs_menu_man + CS_MENU_MAN_DISABLE_SAVE_MENU_OFFSET) as *mut u8;
    let prev = unsafe { dsm.read_volatile() };
    if prev != 0 {
        unsafe { dsm.write_volatile(0) };
        let n = SYSTEM_QUIT_DISABLE_SAVE_MENU_CLEAR_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= 5 || n.is_multiple_of(120) {
            append_autoload_debug(format_args!(
                "system-quit-quickload: cleared stale CSMenuMan->disableSaveMenu (was {prev}) #{n} source={source} -- native quit-save was gated OFF (bc4 freezes at 1, world never tears down); now unblocked so bc4 pumps 1->2->3"
            ));
        }
    }
    prev as i32
}

/// Drive the return-title predicate `GameMan+0xbc4` straight to ready(3) right after the native request
/// set it to 1. Saving is disabled by design (the in-game "Save Game" button is the only save writer),
/// and the quit-save is the only native pump of bc4 1->2->3 (1.16.1 dump FUN_14067b840: the 1->2
/// advance needs a successful disk write `cVar4 != 0`). Forcing ready (a) satisfies the final-functor
/// gate in `product_core_autoload_tick`, which submits the return-title job that sets rt5d, and
/// (b) suppresses the quit-save: `ShouldSave` and `FUN_140679460` (1.16.1 dump) both require
/// bc4 != 3, so no disk write and no "failed to save" popup. Returns the pre-force value (-1 if
/// GameMan is unavailable). The incoming world's STEP_MoveMap(18) finalize gate (blocked while
/// bc4 != 0) is released later by the streamed-and-parked bc4->0 clear on the game task.
pub(crate) unsafe fn system_quit_force_return_title_bc4_ready(base: usize, source: &str) -> i32 {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const HEAP_LO: usize = 0x10000;
    const GAME_MAN_SINGLETON_RVA: usize = er_game_base::rva::GAME_MAN_SINGLETON_RVA;
    let gm = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GAME_MAN_SINGLETON_RVA,
            "GAME_MAN_SINGLETON_RVA",
        ))
    }
    .unwrap_or(NULL);
    if gm < HEAP_LO {
        return -1;
    }
    let bc4p = (gm + GAME_MAN_RETURN_TITLE_JOB_PREDICATE_BC4_OFFSET) as *mut i32;
    let prev = unsafe { bc4p.read_volatile() };
    unsafe { bc4p.write_volatile(GAME_MAN_RETURN_TITLE_JOB_PREDICATE_READY as i32) };
    let n = SYSTEM_QUIT_BC4_FORCE_READY_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    append_autoload_debug(format_args!(
        "system-quit-quickload: forced return-title bc4 {prev}->READY(3) #{n} source={source} -- save disabled by design, so the game never pumps bc4 via the quit-save; this both fires the final functor and suppresses the quit-save (no disk write)"
    ));
    prev
}

/// Diagnostic (switch-2 save-freeze): the quit-save orchestrator `FUN_140afb970` (RE of the 1.16.1 dump)
/// gates the save on three conditions, any of which blocks it and freezes `bc4` at 1: (a) `BOOL_143d856a0`
/// -- the load-active / title-accept latch, 2.7.2.0 RVA `0x3d8c740` -- must be 0 (it returns early otherwise); (b)
/// `GameMan->save_state` (== our b80 offset) must be 0 (`FUN_14067a170`); (c) the menu gate `FUN_14080d660`:
/// `*(CSMenuMan+0x80)->0x290` (byte) == 0 and `->0x298` (qword) == 0. Logs all three during the switch
/// to name the blocker. Read-only.
pub(crate) unsafe fn system_quit_log_save_gates(base: usize, source: &str) {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const HEAP_LO: usize = 0x10000;
    // The engine SHUTDOWN/CLEANUP flag, not a "force latch" -- read-only here. See
    // er_title_flow::TITLE_ACCEPT_LATCH_RVA for the evidence.
    const FORCE_LATCH_RVA: usize = TITLE_ACCEPT_LATCH_RVA;
    const GAME_MAN_SINGLETON_RVA: usize = er_game_base::rva::GAME_MAN_SINGLETON_RVA;
    let n = SYSTEM_QUIT_SAVE_GATE_DIAG_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    if !(n <= 8 || n.is_multiple_of(240)) {
        return;
    }
    let force = unsafe {
        safe_read_u8(er_game_base::mem::game_data_addr(
            base,
            FORCE_LATCH_RVA,
            "FORCE_LATCH_RVA",
        ))
    }
    .unwrap_or(0xff);
    let gm = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GAME_MAN_SINGLETON_RVA,
            "GAME_MAN_SINGLETON_RVA",
        ))
    }
    .unwrap_or(NULL);
    let (save_state, bc4) = if gm >= HEAP_LO {
        (
            unsafe { safe_read_i32(gm + GAME_MAN_SAVE_STATE_B80_OFFSET) }.unwrap_or(-1),
            unsafe { safe_read_i32(gm + GAME_MAN_RETURN_TITLE_JOB_PREDICATE_BC4_OFFSET) }
                .unwrap_or(-1),
        )
    } else {
        (-1, -1)
    };
    let csm = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        ))
    }
    .unwrap_or(NULL);
    let sub = if csm >= HEAP_LO {
        unsafe { safe_read_usize(csm + 0x80) }.unwrap_or(NULL)
    } else {
        NULL
    };
    let (m290, m298) = if sub >= HEAP_LO {
        (
            unsafe { safe_read_u8(sub + 0x290) }.unwrap_or(0xff),
            unsafe { safe_read_usize(sub + 0x298) }.unwrap_or(usize::MAX),
        )
    } else {
        (0xff, usize::MAX)
    };
    let menu_gate_ok = m290 == 0 && m298 == 0;
    let blocker = if force != 0 {
        "FORCE_LATCH(0x143d8c740!=0)"
    } else if save_state != 0 {
        "save_state!=0"
    } else if !menu_gate_ok {
        "MENU_GATE(CSMenuMan+0x80.290/298)"
    } else {
        "NONE(save should run)"
    };
    append_autoload_debug(format_args!(
        "save-gate-diag #{n} source={source}: force=0x{force:x} save_state={save_state} bc4={bc4} menu290=0x{m290:x} menu298=0x{m298:x} menu_gate_ok={menu_gate_ok} -> quit-save blocked by {blocker}"
    ));
}

pub(crate) unsafe fn system_quit_submit_direct_return_title_chain(
    base: usize,
    system_dialog: usize,
    source: &str,
) -> bool {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const HEAP_LO: usize = 0x10000;
    if SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.load(Ordering::SeqCst) != 0 {
        return true;
    }
    let phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    if !(SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
        ..SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF)
        .contains(&phase)
    {
        return true;
    }
    if system_dialog < HEAP_LO {
        append_autoload_debug(format_args!(
            "system-quit-quickload: direct return-title chain abort source={source} -- system_dialog=0x{system_dialog:x} not heap-like"
        ));
        return false;
    }
    let queue = system_dialog + 0x10;
    let list = system_dialog + 0x50;
    SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_LAST_DIALOG.store(system_dialog, Ordering::SeqCst);
    let Ok(ready_addr) = game_rva(MENU_JOB_QUEUE_READY_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-quickload: direct return-title chain abort source={source} -- queue-ready rva 0x{MENU_JOB_QUEUE_READY_RVA:x} unresolved"
        ));
        return false;
    };
    let ready_fn: unsafe extern "system" fn(usize) -> u8 =
        unsafe { std::mem::transmute(ready_addr) };
    let queue_ready = unsafe { ready_fn(queue) } != 0;
    SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_LAST_QUEUE_READY
        .store(queue_ready as usize, Ordering::SeqCst);
    if !queue_ready {
        let waits = SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_READY_BLOCK_COUNT
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        if waits <= 3 || waits.is_multiple_of(60) {
            let head = unsafe { safe_read_usize(queue) }.unwrap_or(NULL);
            let pending6 = unsafe { safe_read_usize(queue + 0x30) }.unwrap_or(NULL);
            append_autoload_debug(format_args!(
                "system-quit-quickload: direct return-title chain WAIT source={source} waits={waits} queue not ready dialog=0x{system_dialog:x} queue=0x{queue:x} head=0x{head:x} field6=0x{pending6:x}"
            ));
        }
        return false;
    }
    // The native return-title request (2.7.2.0 0x67b6a0; 1.16.1 dump FUN_14080dd00) sets
    // GameMan.saveRequested and GameMan+0xbc4 = 1. Without it bc4 stays 0: the game never sees a
    // pending return-to-title and our final functor (gated on bc4==ready) never fires (observed
    // 2026-07-01: menus closed, still in-world, functor_call_count=0). A plain GameMan field write,
    // safe from this menu-pump-owned path. Fired once.
    if SYSTEM_QUIT_QUICKLOAD_RETURN_TITLE_REQUEST_COUNT.load(Ordering::SeqCst) == 0 {
        match game_rva(SYSTEM_QUIT_RETURN_TITLE_REQUEST_RVA) {
            Ok(req_addr) => {
                let request_fn: unsafe extern "system" fn() =
                    unsafe { std::mem::transmute(req_addr) };
                unsafe { request_fn() };
                SYSTEM_QUIT_QUICKLOAD_RETURN_TITLE_REQUEST_COUNT.fetch_add(1, Ordering::SeqCst);
                // Keyed on the request just fired, not a frame counter.
                let bc4_prev = unsafe { system_quit_force_return_title_bc4_ready(base, source) };
                append_autoload_debug(format_args!(
                    "system-quit-quickload: native return-title REQUEST fired 0x{req_addr:x} source={source} -- set saveRequested + bc4=1, then forced bc4 {bc4_prev}->READY(3) (save disabled by design; functor can fire, quit-save suppressed)"
                ));
            }
            Err(_) => append_autoload_debug(format_args!(
                "system-quit-quickload: return-title request rva 0x{SYSTEM_QUIT_RETURN_TITLE_REQUEST_RVA:x} unresolved source={source}"
            )),
        }
    }
    // No native confirm chain is submitted. `SYSTEM_QUIT_RETURN_TITLE_CHAIN_BUILDER_RVA` (2.7.2.0
    // 0x79ea30) builds a five-job FixOrderJobSequence whose head is a MessageBox job (1.16.2
    // FUN_1407b73d0) carrying `GetGR_Dialogues(110000)`, "Save the game and return to title menu?"
    // (anchor L"\u{6c7a}\u{5b9a}"). Its only effect is the yes/no gate before the final job,
    // `SYSTEM_QUIT_RETURN_TITLE_FINAL_JOB_BUILDER_RVA` (2.7.2.0 0x1407a09c0; 1.16.2 FUN_14079f690),
    // which we submit without UI from the bc4==ready path (that path also owns
    // `system_quit_save_swap_recommit_after_return_title_save`). Submitting the chain built a
    // `CS::MessageBoxDialog` (callers 0x1407b17f7 in the factory 0x1407b1720, 0x1407ae5ec
    // CS::MenuWindowJob::Run, 0x1407ab5eb FixOrderJobSequence::Run) and held the queue not-ready.
    // The counter is what the bc4==ready path gates on.
    SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.fetch_add(1, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "system-quit-quickload: direct return-title chain ARMED source={source} dialog=0x{system_dialog:x} queue=0x{queue:x} list=0x{list:x} -- native confirm chain 0x{SYSTEM_QUIT_RETURN_TITLE_CHAIN_BUILDER_RVA:x} deliberately NOT submitted (its head is the GR_Dialogues(110000) return-to-title MessageBox); the final functor fires from the bc4==READY path"
    ));
    true
}

pub(crate) unsafe fn system_quit_profile_select_top_menu_tick() {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    let hidden = SYSTEM_QUIT_REAL_WINDOWS_HIDDEN.load(Ordering::SeqCst) != 0;
    let profile = SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst);
    if !hidden {
        return;
    }
    if profile == 0 {
        // ProfileSelect has closed. Never submit the return-title chain from this game-task tick: it
        // runs concurrently with the game's menu/Scaleform pump and corrupts it (observed: execute
        // faults into Scaleform string data). The close and the submit both happen in menu-pump
        // ownership (dialog+0x1e8=Success pops the window job; the MenuWindowJob::Run hook submits).
        // A save-picker navigation close has a resubmit queued, and its staged rows must survive.
        if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst) == SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE
            && !save_picker_resubmit_pending()
        {
            if let Ok(base) = game_module_base() {
                unsafe {
                    system_quit_restore_real_system_windows(
                        base,
                        "restore-real-profile-closed-without-load",
                    )
                };
            } else {
                unsafe {
                    system_quit_save_swap_restore_profile_summary(
                        "profile-select-closed-without-load-no-base",
                    )
                };
                unsafe {
                    system_quit_reset_profile_select_state(
                        "profile-select-closed-without-load-no-base",
                    )
                };
            }
        }
        return;
    }
    if let Ok(base) = game_module_base() {
        unsafe { system_quit_save_swap_poll_preview(base) };
    }
    let list = SYSTEM_QUIT_TOP_HIDE_LIST.load(Ordering::SeqCst);
    if list == 0 {
        return;
    }
    let count = unsafe { safe_read_usize(list + 0x48) }.unwrap_or(0);
    let still_present = (0..count.min(8)).any(|idx| {
        unsafe { safe_read_usize(system_quit_list_slot_addr(list, idx)) }.unwrap_or(NULL) == profile
    });
    if still_present {
        return;
    }
    if save_picker_resubmit_pending() {
        // Mid picker navigation: the window left the list on its way to a menu-pump-owned
        // resubmit; restoring from this game-task tick would clobber the staged rows.
        return;
    }
    if let Ok(base) = game_module_base() {
        unsafe { system_quit_restore_real_system_windows(base, "restore-real-profile-left-list") };
    } else {
        unsafe { system_quit_reset_profile_select_state("restore-real-profile-left-list-no-base") };
    }
}

/// Result of resolving one named OptionSetting child and reading its DisplayInfo.Visible.
pub(crate) struct OptionSettingPaneSample {
    /// `assignComponentWithName` returned a live out proxy (not 0 / not the null sentinel).
    resolved: bool,
    /// The resolved child's CSScaleformValue is a live DisplayObject (`(dataType & MASK) == VALUE`).
    #[allow(dead_code)]
    // Retained: Populated for the gate diagnosis this sample exists to record; nothing reads it back yet.
    is_display: bool,
    /// DisplayInfo.Visible byte was nonzero after the `GetDisplayInfo` vcall.
    visible: bool,
    /// Raw dataType (for gate diagnosis when `is_display` is false).
    datatype: i32,
}

/// Read-only: resolve one named child of the OptionSetting root proxy and read its
/// DisplayInfo.Visible, with `push_stats_text_on_row`'s resolve/guard/release: native
/// `assignComponentWithName` into a zeroed out proxy, the 7e7 game-image guard on the vptr chain
/// before any dispatch, and `~CSScaleformValue` on the out proxy's embedded value (+0x28), run once
/// per resolved proxy.
pub(crate) unsafe fn resolve_optionsetting_pane(
    base: usize,
    assign: unsafe extern "system" fn(usize, usize, usize) -> usize,
    dtor: unsafe extern "system" fn(usize),
    root_proxy: usize,
    name: &str,
) -> OptionSettingPaneSample {
    debug_assert!(name.ends_with('\0'), "pane name must be NUL-terminated");
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // The binder fully constructs the out proxy before reading it; a zeroed 0x80-byte buffer mirrors
    // the native uninitialized stack slot. Names carry no '%', safe as the binder's printf format.
    let mut out_buf = [0u8; SCENE_OBJ_PROXY_STACK_BYTES];
    let out = unsafe {
        assign(
            root_proxy,
            out_buf.as_mut_ptr() as usize,
            name.as_ptr() as usize,
        )
    };
    if out == 0 || out == null {
        return OptionSettingPaneSample {
            resolved: false,
            is_display: false,
            visible: false,
            datatype: 0,
        };
    }
    let cs_value = out + SCENE_OBJ_PROXY_EMBEDDED_VALUE_OFFSET;
    let (is_display, visible, datatype) = unsafe { read_scaleform_pane_visible(base, cs_value) };
    unsafe { dtor(cs_value) };
    OptionSettingPaneSample {
        resolved: true,
        is_display,
        visible,
        datatype,
    }
}

/// Read `DisplayInfo.Visible` from a `CSScaleformValue` at `cs_value`. Returns
/// `(is_display, visible, datatype)`. Read-only: the `GetDisplayInfo` vcall only fills a local buffer,
/// and the caller owns the value's lifetime. 7e7 guard before any dispatch: the vtable
/// (`*objectInterface`) and the resolved fn must be in the game image.
pub(crate) unsafe fn read_scaleform_pane_visible(
    base: usize,
    cs_value: usize,
) -> (bool, bool, i32) {
    let object_interface =
        unsafe { safe_read_usize(cs_value + CSSCALEFORMVALUE_OBJECT_INTERFACE_OFFSET) }
            .unwrap_or(0);
    let datatype =
        unsafe { safe_read_i32(cs_value + CSSCALEFORMVALUE_DATATYPE_OFFSET) }.unwrap_or(0);
    let value_handle =
        unsafe { safe_read_usize(cs_value + CSSCALEFORMVALUE_HANDLE_OFFSET) }.unwrap_or(0);
    let is_display =
        (datatype & CSSCALEFORMVALUE_DISPLAY_TYPE_MASK) == CSSCALEFORMVALUE_DISPLAY_TYPE_VALUE;
    if !is_display {
        return (false, false, datatype);
    }
    let vfptr = unsafe { safe_read_usize(object_interface) }.unwrap_or(0);
    let getfn = if vfptr != 0 {
        unsafe { safe_read_usize(vfptr + CSSCALEFORMVALUE_GET_DISPLAY_INFO_VTABLE_SLOT) }
            .unwrap_or(0)
    } else {
        0
    };
    let guarded = object_interface != 0
        && vfptr != 0
        && vtable_in_game_image(vfptr, base)
        && getfn != 0
        && vtable_in_game_image(getfn, base);
    if !guarded {
        OPTIONSETTING_PANE_GUARD_SKIPS.fetch_add(1, Ordering::SeqCst);
        return (true, false, datatype);
    }
    let getfn: unsafe extern "system" fn(usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(getfn) };
    let mut info = [0u8; OPTIONSETTING_DISPLAY_INFO_BYTES];
    unsafe { getfn(object_interface, value_handle, info.as_mut_ptr() as usize) };
    (
        true,
        info[OPTIONSETTING_DISPLAY_INFO_VISIBLE_OFFSET] != 0,
        datatype,
    )
}

pub(crate) fn wide_ptr_starts_with_ascii(ptr: usize, ascii: &[u8]) -> bool {
    if ptr == TITLE_OWNER_SCAN_START_ADDRESS || ascii.is_empty() {
        return false;
    }
    for (idx, &want) in ascii.iter().enumerate() {
        let Some(unit) = (unsafe { safe_read_u16(ptr + idx * 2) }) else {
            return false;
        };
        if unit != want as u16 {
            return false;
        }
    }
    true
}

/// Which of the five Quit-tab labels a row carries (0 = none of ours). Telemetry only
/// (`oracle_optionsetting_active_row_quit_label_mask`); the routing identity lives in
/// `system_quit_row_label_at`.
///
/// "Load Character from File" is tested before "Load Character" because the first starts with the
/// second.
pub(crate) fn optionsetting_quit_label_kind(label_ptr: usize) -> usize {
    if wide_ptr_starts_with_ascii(label_ptr, b"Save Game") {
        1
    } else if wide_ptr_starts_with_ascii(label_ptr, b"Load Character from File") {
        3
    } else if wide_ptr_starts_with_ascii(label_ptr, b"Load Character") {
        2
    } else if wide_ptr_starts_with_ascii(label_ptr, b"Return to Desktop") {
        4
    } else if wide_ptr_starts_with_ascii(label_ptr, b"Load Build from URL") {
        5
    } else {
        0
    }
}

pub(crate) fn hash_wide_label_ptr(label_ptr: usize) -> usize {
    let mut hash = FNV1A64_OFFSET_BASIS as usize;
    if label_ptr == TITLE_OWNER_SCAN_START_ADDRESS {
        return hash;
    }
    for idx in 0..48usize {
        let Some(unit) = (unsafe { safe_read_u16(label_ptr + idx * 2) }) else {
            break;
        };
        // Preserve this diagnostic signature's historical non-FNV multiplier exactly. It is not
        // a content fingerprint and therefore is not routed through the canonical FNV round.
        hash ^= unit as usize;
        hash = hash.wrapping_mul(0x1000_0000_01b3usize);
        if unit == 0 {
            break;
        }
    }
    hash
}

pub(crate) unsafe fn sample_optionsetting_active_row_table(
    current_dialog: usize,
    current_tab: usize,
    actively_shown: bool,
) {
    const HEAP_LO: usize = 0x10000;
    const MAX_ROWS: usize = 16;
    pub(crate) use er_telemetry_core::counters::OPTIONSETTING_ROW_LAST_LOG_KEY;
    if !actively_shown || current_dialog < HEAP_LO {
        return;
    }
    let count = unsafe {
        safe_read_usize(current_dialog + PROPERTY_EDIT_DIALOG_PROPERTY_COUNT_1AF0_OFFSET)
    }
    .unwrap_or(0)
    .min(MAX_ROWS);
    let properties = current_dialog + PROPERTY_EDIT_DIALOG_PROPERTIES_1268_OFFSET;
    let aligned_properties = (properties + 0x7) & !0x7;
    // Compare controllers: the `+0xa8` "action object" is only `controller + 0x70` (its inline
    // std::function storage). Requiring the row table's dialog stops a dead dialog's captured
    // controller matching a reused heap address. Diagnostic only.
    let table_dialog = SYSTEM_QUIT_ROW_TABLE_DIALOG.load(Ordering::SeqCst);
    let table_live = table_dialog != 0 && table_dialog == current_dialog;
    let quickload_controller = if table_live {
        SYSTEM_QUIT_LOAD_PROFILE_CONTROLLER_LAST_OBJECT.load(Ordering::SeqCst)
    } else {
        0
    };
    let open_profiles_controller = if table_live {
        SYSTEM_QUIT_OPEN_SAVE_DIR_CONTROLLER_LAST_OBJECT.load(Ordering::SeqCst)
    } else {
        0
    };
    let build_url_controller = if table_live {
        SYSTEM_QUIT_LOAD_BUILD_URL_CONTROLLER_LAST_OBJECT.load(Ordering::SeqCst)
    } else {
        0
    };
    let generate_link_controller = if table_live {
        SYSTEM_QUIT_GENERATE_BUILD_LINK_CONTROLLER_LAST_OBJECT.load(Ordering::SeqCst)
    } else {
        0
    };
    let native_save_controller = if table_live {
        SYSTEM_QUIT_NATIVE_SAVE_GAME_CONTROLLER_LAST_OBJECT.load(Ordering::SeqCst)
    } else {
        0
    };
    let mut cloned_mask = 0usize;
    let mut native_save_mask = 0usize;
    let mut quit_label_mask = 0usize;
    let mut action_hash = fnv1a64(b"") as usize;
    let mut label_hash = fnv1a64(b"") as usize;
    for row_idx in 0..count {
        let row = aligned_properties + EDIT_PROPERTY_SIZE.saturating_mul(row_idx);
        let controller =
            unsafe { safe_read_usize(row + EDIT_PROPERTY_CONTROLLER_OFFSET) }.unwrap_or(0);
        let action = if controller != 0 {
            unsafe {
                safe_read_usize(controller + PROPERTY_NEW_BUTTON_CONTROLLER_ACTION_OBJECT_OFFSET)
            }
            .unwrap_or(0)
        } else {
            0
        };
        action_hash = action_hash.rotate_left(5) ^ action.wrapping_mul(0x9e37_79b9_7f4a_7c15usize);
        let label_ptr = unsafe { safe_read_usize(row + 0x8) }.unwrap_or(0);
        let row_label_hash = hash_wide_label_ptr(label_ptr);
        label_hash = label_hash.rotate_left(7) ^ row_label_hash;
        if optionsetting_quit_label_kind(label_ptr) != 0 {
            quit_label_mask |= 1usize << row_idx;
        }
        if controller != 0
            && (controller == quickload_controller
                || controller == open_profiles_controller
                || controller == build_url_controller
                || controller == generate_link_controller)
        {
            cloned_mask |= 1usize << row_idx;
        }
        if controller != 0 && controller == native_save_controller {
            native_save_mask |= 1usize << row_idx;
        }
    }
    OPTIONSETTING_ACTIVE_ROW_SAMPLE_COUNT.fetch_add(1, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_DIALOG.store(current_dialog, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_TAB.store(current_tab, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_COUNT.store(count, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_CLONED_MASK.store(cloned_mask, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_NATIVE_SAVE_MASK.store(native_save_mask, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_ACTION_HASH.store(action_hash, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_LABEL_HASH.store(label_hash, Ordering::SeqCst);
    OPTIONSETTING_ACTIVE_ROW_QUIT_LABEL_MASK.store(quit_label_mask, Ordering::SeqCst);
    if current_tab == 0 && cloned_mask != 0 {
        OPTIONSETTING_GAME_OPTIONS_CLONED_ROW_HITS.fetch_add(1, Ordering::SeqCst);
    }
    if current_tab == 0 && quit_label_mask != 0 {
        OPTIONSETTING_GAME_OPTIONS_QUIT_LABEL_HITS.fetch_add(1, Ordering::SeqCst);
    }
    let log_key = ((current_tab & 0xff) << 56)
        ^ ((count & 0xff) << 48)
        ^ ((cloned_mask & 0xff) << 32)
        ^ ((native_save_mask & 0xff) << 24)
        ^ ((quit_label_mask & 0xff) << 16)
        ^ (action_hash & 0xffff);
    if OPTIONSETTING_ROW_LAST_LOG_KEY.swap(log_key, Ordering::SeqCst) != log_key
        || (current_tab == 0 && (cloned_mask != 0 || quit_label_mask != 0))
    {
        append_autoload_debug(format_args!(
            "optionsetting-rows: active tab={current_tab} dialog=0x{current_dialog:x} count={count} cloned_mask=0x{cloned_mask:x} native_save_mask=0x{native_save_mask:x} quit_label_mask=0x{quit_label_mask:x} action_hash=0x{action_hash:x} label_hash=0x{label_hash:x} table_live={table_live} quickload_controller=0x{quickload_controller:x} open_profiles_controller=0x{open_profiles_controller:x} native_save_controller=0x{native_save_controller:x}"
        ));
    }
}

/// Read-only oracle: on OptionSetting menu re-entry, read whether the option-row pane display
/// objects are actually visible. Detects the "blank Game Options pane" bug (tab strip + footer
/// render, row list is black) without pixels, and repairs it by re-running the native tab select.
/// Runs on the menu/game thread (the `MenuWindowJob::Run` hook), as GFx vcalls require.
pub(crate) unsafe fn sample_optionsetting_pane_visibility(base: usize, option_window: usize) {
    pub(crate) use er_telemetry_core::counters::OPTIONSETTING_LAST_ACTIVE_TAB;
    if option_window == 0 || option_window < OPTIONSETTING_WINDOW_MIN_PTR {
        return;
    }
    // Always the binder itself, never `TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_ORIG`: that holds the
    // four-argument `CS::SceneObjProxy::SceneObjProxy` trampoline, and the three-argument transmute
    // below crashed in the game's `strchr(text, '/')` (run br-20260924-005955-a1fb). Off 2.7.2.0
    // `gated_game_fn` refuses and this oracle does not sample.
    let assign_addr = match crate::gated_game_fn(
        TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA,
        "TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA",
    ) {
        Some(address) => address,
        None => return,
    };
    let assign: unsafe extern "system" fn(usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(assign_addr) };
    let dtor: unsafe extern "system" fn(usize) = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(CSSCALEFORMVALUE_DTOR_RVA, "CSSCALEFORMVALUE_DTOR_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let root_proxy = option_window + OPTION_SETTING_ROOT_PROXY_OFFSET;

    // The pane CONTAINER: its resolved-but-not-visible state is the direct blank-pane signature.
    let wl = unsafe {
        resolve_optionsetting_pane(
            base,
            assign,
            dtor,
            root_proxy,
            OPTIONSETTING_WINDOWLIST_NAME,
        )
    };

    // Bit index = pane order.
    let mut resolved_mask: usize = 0;
    let mut visible_mask: usize = 0;
    for (idx, &name) in OPTIONSETTING_PANE_NAMES.iter().enumerate() {
        let sample = unsafe { resolve_optionsetting_pane(base, assign, dtor, root_proxy, name) };
        if sample.resolved {
            resolved_mask |= 1usize << idx;
        }
        if sample.visible {
            visible_mask |= 1usize << idx;
        }
    }

    let composite = option_window + OPTIONSETTING_COMPOSITE_OFFSET;
    let composite_bound =
        unsafe { safe_read_usize(composite + OPTIONSETTING_COMPOSITE_CURRENT_PANE_OFFSET) }
            .map(|v| v != 0)
            .unwrap_or(false);

    // The real signal: the game's tab-select (1.16.1 dump FUN_14093b850) toggles SetVisible on the
    // current tab dialog's embedded proxy at dialog+0x1200; the named WindowList children always read
    // Visible=0. Current dialog = *(composite+0xb8).
    let current_dialog =
        unsafe { safe_read_usize(composite + OPTIONSETTING_COMPOSITE_CURRENT_PANE_OFFSET) }
            .unwrap_or(0);
    let (cur_is_display, cur_visible, cur_dt) = if current_dialog >= OPTIONSETTING_WINDOW_MIN_PTR {
        unsafe {
            read_scaleform_pane_visible(
                base,
                current_dialog
                    + OPTIONSETTING_DIALOG_PANE_PROXY_OFFSET
                    + SCENE_OBJ_PROXY_EMBEDDED_VALUE_OFFSET,
            )
        }
    } else {
        (false, false, 0)
    };

    // CSMenuMan flag byte bit 0x4 = the window is drawn this frame; the OptionSetting
    // MenuWindowJob::Run also fires during preload/hidden states.
    let menu_id = unsafe { safe_read_u16(option_window + 0x180) }.unwrap_or(u16::MAX);
    let cs_menu_man = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        ))
    }
    .unwrap_or(0);
    let flag = if menu_id < 0x47 && cs_menu_man >= OPTIONSETTING_WINDOW_MIN_PTR {
        unsafe { safe_read_u8(cs_menu_man + 0x90 + menu_id as usize) }.unwrap_or(0)
    } else {
        0
    };
    let actively_shown = (flag & OPTIONSETTING_FLAG_ACTIVELY_SHOWN_BIT) != 0;
    if actively_shown && cur_is_display && cur_visible {
        OPTIONSETTING_CURRENT_PANE_EVER_VISIBLE.store(1, Ordering::SeqCst);
    }
    let ever_visible = OPTIONSETTING_CURRENT_PANE_EVER_VISIBLE.load(Ordering::SeqCst) != 0;

    // SettingTabControl (window+0x1870) -> tab view (+0x10) -> selected index (+0xd4).
    let tab_view = unsafe {
        safe_read_usize(
            option_window + OPTIONSETTING_TAB_CONTROL_OFFSET + OPTIONSETTING_TAB_VIEW_OFFSET,
        )
    }
    .unwrap_or(0);
    let current_tab = if tab_view >= OPTIONSETTING_WINDOW_MIN_PTR {
        unsafe { safe_read_i32(tab_view + OPTIONSETTING_TAB_VIEW_SELECTED_INDEX_OFFSET) }
            .map(|v| v as usize)
            .unwrap_or(usize::MAX)
    } else {
        usize::MAX
    };
    OPTIONSETTING_CURRENT_TAB.store(current_tab, Ordering::SeqCst);
    if actively_shown {
        OPTIONSETTING_LAST_ACTIVE_TAB.store(current_tab, Ordering::SeqCst);
    } else {
        OPTIONSETTING_LAST_ACTIVE_TAB.store(usize::MAX, Ordering::SeqCst);
    }
    unsafe { sample_optionsetting_active_row_table(current_dialog, current_tab, actively_shown) };

    // Secondary diagnostic only: this named-child signature is constant, not the bug.
    let named_blank = wl.visible && visible_mask == 0;
    // A healthy pane was seen earlier, and now the actively shown current pane is hidden.
    let real_blank =
        ever_visible && actively_shown && current_dialog != 0 && cur_is_display && !cur_visible;

    // Repair with the native tab-select refresh: a bare SetVisible leaves DisplayInfo.Visible false.
    // composite+0xb8 is first set to current_dialog so the select's state copy is a self-copy rather
    // than stale Quit->Game.
    if real_blank
        && current_tab < OPTIONSETTING_COMPOSITE_PANE_CACHE_COUNT
        && let Ok(select_addr) = game_rva(OPTIONSETTING_DIALOG_REFRESH_SELECTED_ROW_RVA)
    {
        unsafe {
            *((composite + OPTIONSETTING_COMPOSITE_CURRENT_PANE_OFFSET) as *mut usize) =
                current_dialog;
        }
        let select_tab: unsafe extern "system" fn(usize, i32) =
            unsafe { std::mem::transmute(select_addr) };
        unsafe { select_tab(composite, current_tab as i32) };
        OPTIONSETTING_PANE_FIX_APPLIED.fetch_add(1, Ordering::SeqCst);
    }

    OPTIONSETTING_PANE_LAST_WINDOWLIST_RESOLVED.store(wl.resolved as usize, Ordering::SeqCst);
    OPTIONSETTING_PANE_LAST_WINDOWLIST_VISIBLE.store(wl.visible as usize, Ordering::SeqCst);
    OPTIONSETTING_PANE_LAST_DATATYPE.store(wl.datatype as u32 as usize, Ordering::SeqCst);
    OPTIONSETTING_PANE_LAST_RESOLVED_MASK.store(resolved_mask, Ordering::SeqCst);
    OPTIONSETTING_PANE_LAST_VISIBLE_MASK.store(visible_mask, Ordering::SeqCst);
    OPTIONSETTING_PANE_COMPOSITE_BOUND.store(composite_bound as usize, Ordering::SeqCst);
    OPTIONSETTING_CURRENT_DIALOG.store(current_dialog, Ordering::SeqCst);
    OPTIONSETTING_CURRENT_PANE_VISIBLE.store(cur_visible as usize, Ordering::SeqCst);
    OPTIONSETTING_CURRENT_PANE_DATATYPE.store(cur_dt as u32 as usize, Ordering::SeqCst);
    OPTIONSETTING_ACTIVELY_SHOWN.store(actively_shown as usize, Ordering::SeqCst);
    OPTIONSETTING_LAST_FLAG.store(flag as usize, Ordering::SeqCst);
    if named_blank {
        OPTIONSETTING_PANE_BLANK_DETECTED_COUNT.fetch_add(1, Ordering::SeqCst);
    }
    if real_blank {
        OPTIONSETTING_REAL_BLANK_DETECTED_COUNT.fetch_add(1, Ordering::SeqCst);
        OPTIONSETTING_CURRENT_TAB_AT_BLANK.store(current_tab, Ordering::SeqCst);
    }
    let n = OPTIONSETTING_PANE_SAMPLE_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    if n <= OPTIONSETTING_PANE_SAMPLE_LOG_CAP || real_blank {
        append_autoload_debug(format_args!(
            "optionsetting-pane: sample #{n} window=0x{option_window:x} tab={current_tab} flag=0x{flag:x} actively_shown={actively_shown} current_dialog=0x{current_dialog:x} current_pane(display={cur_is_display} visible={cur_visible} dt=0x{:x}) ever_visible={ever_visible} real_blank={real_blank} | named(wl_visible={} mask=0x{visible_mask:x} named_blank={named_blank}) guard_skips={}",
            cur_dt as u32,
            wl.visible,
            OPTIONSETTING_PANE_GUARD_SKIPS.load(Ordering::SeqCst)
        ));
    }
}

/// Hand the orphan-close gate's one-shot log guards back, so each switch reports for itself.
///
/// Called from `system_quit_arm_quickload_autoload`: a once-per-process guard would only report the
/// boot Continue, where the gate is supposed to decline.
pub(crate) fn reset_orphan_title_window_diagnostics() {
    ORPHAN_TITLE_GATE_DECLINED_LOGGED.store(false, Ordering::SeqCst);
    ORPHAN_TITLE_NO_WINDOW_LOGGED.store(false, Ordering::SeqCst);
    ORPHAN_TITLE_NO_ADDRESS_LOGGED.store(false, Ordering::SeqCst);
}

/// One-shot log guards for the three ways the orphan close can decline. Each fires once per switch
/// so a refusal is visible without turning the menu frame into a log loop.
static ORPHAN_TITLE_GATE_DECLINED_LOGGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static ORPHAN_TITLE_NO_WINDOW_LOGGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static ORPHAN_TITLE_NO_ADDRESS_LOGGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Ask the game to take back a title window that outlived the title, and count the ones still there.
///
/// The count comes first and depends only on the map and the switch: every pump tick in which a title
/// surface runs while `GameMan+0xc30` names a real map after a committed switch is the defect, and
/// the checker's number must not be silenced by the fix being armed.
///
/// The act is `MENU_WINDOW_CLOSE_WITH_FAILED_RVA`, the game's own `CloseAsFailed(MenuWindow*)`: the
/// window sets its own result, its `MenuWindowJob` runs the finalize on a later tick
/// (`MENU_WINDOW_JOB_FINALIZE_RVA`, 2.7.2.0 0x1407aed70; 1.16.2 `FUN_1407ada40`), and
/// `ExecuteMenuJob` reaps the chain above it. Reaching this function means the job is being run, so
/// the reaper gets its pass. The window pointer is read from `job+0x130` on this frame.
unsafe fn system_quit_close_orphaned_title_window(job: usize, filename: &str) {
    let gm = crate::constants::game_man_ptr_or_null();
    if gm == 0 {
        return;
    }
    let Some(c30) = (unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }) else {
        return;
    };
    if c30 == crate::orphan_title_window::C30_TITLE_DEFAULT {
        return;
    }
    let committed = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 1;
    // Counted only after a committed switch: the boot handoff legitimately runs the title's windows
    // briefly after `GameMan+0xc30` names the incoming map (36 ticks on a clean boot).
    if committed {
        er_telemetry_core::counters::TITLE_SURFACE_RUN_TICKS_IN_WORLD
            .fetch_add(1, Ordering::SeqCst);
    }
    let spent =
        er_telemetry_core::counters::ORPHAN_TITLE_WINDOW_CLOSE_REQUESTS.load(Ordering::SeqCst);
    if !crate::orphan_title_window::orphan_title_window_close_required(
        filename, c30, committed, spent,
    ) {
        // Say which term declined, once per switch.
        if !ORPHAN_TITLE_GATE_DECLINED_LOGGED.swap(true, Ordering::SeqCst) {
            append_autoload_debug(format_args!(
                "orphan-title-window: gate declined for '{filename}' -- is_title_surface={} c30=0x{c30:x} (title default 0x{:x}) switch_committed={committed} spent={spent}/{} -- the false term is the one to fix",
                crate::orphan_title_window::is_title_surface(filename),
                crate::orphan_title_window::C30_TITLE_DEFAULT,
                crate::orphan_title_window::MAX_CLOSE_REQUESTS_PER_SWITCH
            ));
        }
        return;
    }
    // Both refusals below log once per switch, so a declined close is distinguishable from one that
    // was never asked.
    let window =
        unsafe { safe_read_usize(job + MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET) }.unwrap_or(0);
    if window == 0 {
        if !ORPHAN_TITLE_NO_WINDOW_LOGGED.swap(true, Ordering::SeqCst) {
            append_autoload_debug(format_args!(
                "orphan-title-window: refused -- '{filename}' job=0x{job:x} has no owning window at +0x{MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET:x}, so there is nothing to ask the game to close"
            ));
        }
        return;
    }
    let Some(close_addr) = crate::gated_game_fn(
        MENU_WINDOW_CLOSE_WITH_FAILED_RVA,
        "MENU_WINDOW_CLOSE_WITH_FAILED_RVA",
    ) else {
        if !ORPHAN_TITLE_NO_ADDRESS_LOGGED.swap(true, Ordering::SeqCst) {
            append_autoload_debug(format_args!(
                "orphan-title-window: refused -- MENU_WINDOW_CLOSE_WITH_FAILED_RVA 0x{MENU_WINDOW_CLOSE_WITH_FAILED_RVA:x} is refused on this build (not 2.7.2.0), so '{filename}' stays over the world"
            ));
        }
        return;
    };
    // `MENU_WINDOW_CLOSE_WITH_FAILED_RVA` is 2.7.2.0 0x7adbc0, build-checked by `gated_game_fn`; the
    // signature matches the decompile of 1.16.2 `FUN_1407ac890`: one `MenuWindow*` in rcx, no return.
    let close: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(close_addr) };
    let requested = er_telemetry_core::counters::ORPHAN_TITLE_WINDOW_CLOSE_REQUESTS
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        close(window);
    }));
    append_autoload_debug(format_args!(
        "orphan-title-window: asked the game to close '{filename}' window=0x{window:x} job=0x{job:x} via CloseAsFailed 0x{close_addr:x} #{requested} (c30=0x{c30:x} is a real map and this switch committed, so the title job the switch abandoned is drawing over the world) panicked={}",
        outcome.is_err()
    ));
}

/// One-shot latch for the footer close below.
static TITLE_INFORMATION_FOOTER_CLOSED: AtomicUsize = AtomicUsize::new(0);

/// Post-original MenuWindowJob::Run work for System->Quit: System/ProfileSelect resource mapping and
/// the real-system-window hide, the in-world-load abort and return-title submit that complete a
/// profile switch, and save-picker pump maintenance. Called after the original by the PAB detour in
/// `product_core_own_stepper.rs`, the sole owner of `MenuWindowJob::Run` (0x7ae4f0): MinHook installs
/// only one detour per RVA.
pub(crate) unsafe fn system_quit_menu_window_run_post(job: usize, ret: usize) {
    let finalized_profile = system_windows::take_finalized_profile_select();
    if finalized_profile != 0
        && let Ok(base) = game_module_base()
    {
        // A pick owns its own close: picking a save file closes this window and queues a reopen as
        // the slot view (`SAVE_PICKER_OPEN_SLOTS_PENDING`). A restore here would reset the
        // ProfileSelect state, clearing the pending flag and the System dialog the resubmit needs.
        // So the restore runs only for a close nobody claimed: a real backout.
        if save_picker_resubmit_pending()
            || er_quit_menu_core::save_picker_menu::save_picker_resubmit_owns_close()
        {
            append_autoload_debug(format_args!(
                "system-quit-dup: skipped finalizer restore for window=0x{finalized_profile:x}; a picker resubmit owns this close"
            ));
        } else {
            unsafe {
                system_quit_restore_real_system_windows(
                    base,
                    "restore-real-profile-native-finalizer",
                )
            };
        }
    }
    let filename_ptr = unsafe { safe_read_usize(job + 0x60) }.unwrap_or(0);
    let filename = system_quit_read_wide_resource_name(filename_ptr);
    // The title window a switch leaves behind (mechanism in `crate::orphan_title_window`). Closed
    // here because this is the menu pump, where the game issues its own window closes; the drain in
    // `own_load::loaders::load_drive` comes first, and this is the backstop.
    if crate::orphan_title_window::is_title_surface(filename.as_str()) {
        unsafe { system_quit_close_orphaned_title_window(job, filename.as_str()) };
    }
    // Two text fields, separated by resource name: the picker's path editor and the build-url link
    // field (its own movie and placement). The picker's stale-window watchdog must never see the
    // link field's window.
    if filename == save_picker_path_editor::TEXT_INPUT_RESOURCE_NAME {
        let owner =
            unsafe { safe_read_usize(job + MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET) }.unwrap_or(0);
        let state = if owner != 0 {
            unsafe { safe_read_i32(owner + MSGBOX_JOB_RESULT_STATE_1E8_OFFSET) }.unwrap_or_default()
        } else {
            0
        };
        if owner != 0
            && save_picker_note_path_editor_window_state(owner, state)
            && let Ok(base) = game_module_base()
        {
            unsafe { apply_path_editor_window_position(base, owner) };
        }
    }
    if filename == save_picker_path_editor::BUILD_URL_TEXT_INPUT_RESOURCE_NAME {
        let owner =
            unsafe { safe_read_usize(job + MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET) }.unwrap_or(0);
        if owner != 0 {
            let state = unsafe { safe_read_i32(owner + MSGBOX_JOB_RESULT_STATE_1E8_OFFSET) }
                .unwrap_or_default();
            if build_url_note_editor_window_state(owner, state)
                && let Ok(base) = game_module_base()
            {
                unsafe { apply_build_url_editor_window_position(base, owner) };
                // Only while running: after a terminal result its SceneObjProxy teardown has begun
                // and a resolve would return released objects. Drives the end-caret and the live
                // clipboard mirror.
                if text_input_02_990_window_is_live(state) {
                    unsafe { build_url_editor_window_run(base, owner) };
                }
            }
        }
    }
    // The title's publisher/copyright footer, closed once the cover stops. `05_020_TitleInformation`
    // is its own `CS::MenuWindowJob`, named at the same `job+0x60`.
    // `title_native_menu_visual_title_information_hook` is not on this path: run
    // br-20260913-142426-cc94 shows `oracle_title_pab_information_visual_builds = 0`.
    if filename == "05_020_TitleInformation" {
        let window = unsafe { safe_read_usize(job + 0x130) }.unwrap_or(0);
        let stopped = er_telemetry_core::counters::BOOT_VIEW_STOP_MS.load(Ordering::SeqCst) != 0;
        let already = TITLE_INFORMATION_FOOTER_CLOSED
            .swap(usize::from(stopped && window >= 0x10000), Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "title-footer: MenuWindowJob::Run 05_020_TitleInformation window=0x{window:x} cover_stopped={stopped} already_closed={already}"
        ));
        if stopped && already == 0 && window >= 0x10000 {
            let closed = unsafe {
                er_quit_menu_core::save_game_row::system_quit_save_game_close_window(
                    window,
                    "pab_title_information_footer",
                )
            };
            append_autoload_debug(format_args!(
                "title-footer: cancel-close of the publisher/copyright footer returned {closed}"
            ));
        }
    }
    if matches!(
        filename.as_str(),
        "02_000_IngameTop"
            | "02_040_OptionSetting"
            | "02_041_OptionSetting_Trial"
            | "05_010_ProfileSelect"
    ) {
        let owner = unsafe { safe_read_usize(job + 0x130) }.unwrap_or(0);
        let owner_vt = if owner != 0 {
            unsafe { safe_read_usize(owner) }.unwrap_or(0)
        } else {
            0
        };
        let owner_id = if owner != 0 {
            unsafe { safe_read_u16(owner + 0x180) }.unwrap_or(u16::MAX)
        } else {
            u16::MAX
        };
        let list = unsafe { safe_read_usize(job + 0x50) }.unwrap_or(0);
        let prev = match filename.as_str() {
            "02_000_IngameTop" => {
                // One tick per presented frame of the in-world pause menu; the post-release cover
                // watch reads the stamp.
                crate::telemetry::in_game_menu_note_run_tick(job, owner);
                SYSTEM_QUIT_INGAME_TOP_WINDOW.swap(owner, Ordering::SeqCst)
            }
            "02_040_OptionSetting" | "02_041_OptionSetting_Trial" => {
                SYSTEM_QUIT_OPTION_SETTING_WINDOW.swap(owner, Ordering::SeqCst)
            }
            "05_010_ProfileSelect" => {
                // One tick per rendered frame. The live editor's safety gate reads it to decide
                // whether a web-UI edit may apply from the async FrameBegin path or must wait for
                // the in-band row populate.
                er_telemetry_core::counters::PROFILE_SELECT_WINDOW_RUN_TICKS
                    .fetch_add(1, Ordering::SeqCst);
                SYSTEM_QUIT_PROFILE_SELECT_WINDOW.swap(owner, Ordering::SeqCst)
            }
            _ => 0,
        };
        let log_idx = SYSTEM_QUIT_MENU_WINDOW_JOB_RUN_LOG_COUNT.fetch_add(1, Ordering::SeqCst);
        if log_idx < 64 || filename == "05_010_ProfileSelect" {
            append_autoload_debug(format_args!(
                "system-quit-dup: MenuWindowJob::Run resource='{filename}' job=0x{job:x} owner=0x{owner:x} owner_vt=0x{owner_vt:x} owner_id=0x{owner_id:x} prev=0x{prev:x} list_field=0x{list:x} ret=0x{ret:x}"
            ));
        }
        if matches!(
            filename.as_str(),
            "02_040_OptionSetting" | "02_041_OptionSetting_Trial"
        ) && owner != 0
            && let Ok(base) = game_module_base()
        {
            unsafe { sample_optionsetting_pane_visibility(base, owner) };
            // A live `CS::OptionSettingTopDialog`, read on the frame its job runs. Consumes the
            // portrait refresh a Quit-tab build import arms; it re-proves the window's class first.
            unsafe { er_profile_summary_core::quit_panel_portrait_tick(owner) };
        }
        if filename == "05_010_ProfileSelect"
            && let Ok(base) = game_module_base()
        {
            if owner == 0 {
                // A picker close has a queued resubmit; restoring would clobber the staged rows
                // and flash the System menu between pages.
                if !save_picker_resubmit_pending()
                    && !er_quit_menu_core::save_picker_menu::save_picker_resubmit_owns_close()
                {
                    unsafe {
                        system_quit_restore_real_system_windows(
                            base,
                            "restore-real-profile-owner-cleared",
                        )
                    };
                }
            } else {
                unsafe {
                    system_quit_hide_real_system_windows(base, "hide-real-after-profile-select-run")
                };
                // Park the cursor on the lowest slot a previewed foreign save occupies, through the
                // game's `ProfileLoadDialog::SelectSaveSlot`. Retried each frame until the rows
                // exist, consumed on success so the user's own moves are never fought.
                unsafe { system_quit_park_profile_select_cursor(base, owner) };
            }
        }
    }
    // Abort the half-started in-world load. OK on ProfileSelect natively arms GameMan.saveState/b80=2
    // (in-world load via deserialize 0x67c590); our guard skips the deserialize, but the game still
    // advances to saveState=3 and its stuck load blocks the queued return-title chain. While the old
    // world is up, force saveState to idle. Range-gated to `[CONFIRMED, AUTOLOAD_HANDOFF)`: the
    // reload at AUTOLOAD_HANDOFF allocates a new PlayerIns, and zeroing its saveState mid-deserialize
    // makes the GFx text setter dispatch a half-built object (garbage-vtable AV). A plain field
    // write, safe from the menu pump.
    let sq_abort_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    if (SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED..SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF)
        .contains(&sq_abort_phase)
        && unsafe { PlayerIns::local_player_mut() }.is_ok()
    {
        let gm = game_man_ptr_or_null();
        if gm != 0 && gm != TITLE_OWNER_SCAN_START_ADDRESS {
            let ss_ptr = (gm + GAME_MAN_SAVE_STATE_B80_OFFSET) as *mut i32;
            if let Some(ss) = unsafe { safe_read_i32(gm + GAME_MAN_SAVE_STATE_B80_OFFSET) }
                && (ss == GAME_MAN_SAVE_STATE_READING || ss == FULLREAD_B80_RESIDENT)
            {
                unsafe { *ss_ptr = GAME_MAN_SAVE_STATE_IDLE };
                let n = SYSTEM_QUIT_INWORLD_LOAD_ABORT_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                if n <= 8 || n.is_multiple_of(120) {
                    append_autoload_debug(format_args!(
                        "system-quit-quickload: aborted stuck in-world load transition #{n} saveState={ss}->0 (old world still up) so return-title chain can run"
                    ));
                }
            }
        }
    }
    // Save-flow and picker maintenance run from
    // `er_quit_menu_core::save_picker_menu::save_flow_menu_pump`, which every host reaches.
    // The build-url link field submits a native SoftwareKeyboardJob, which must not happen on the
    // game task.
    unsafe { build_url_editor_menu_pump() };
    // Return-title submit from the menu pump's own frame, which avoids the Scaleform race of the
    // game-task tick. Only between RETURN_TITLE_REQUESTED and AUTOLOAD_HANDOFF, once ProfileSelect
    // has closed: after the handoff the picked slot's SetState5/MoveMap stream owns the session,
    // and a second request would leave GameMan+0xbc4=3 stale, blocking MoveMap(18)'s finalize.
    let quickload_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    if (SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
        ..SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF)
        .contains(&quickload_phase)
        && SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst) == 0
        && SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.load(Ordering::SeqCst) == 0
        && let Ok(base) = game_module_base()
    {
        let system_dialog = SYSTEM_QUIT_QUICKLOAD_RETURN_CHAIN_SYSTEM_DIALOG.load(Ordering::SeqCst);
        if system_dialog != 0 && system_dialog != TITLE_OWNER_SCAN_START_ADDRESS {
            let _ = unsafe {
                system_quit_submit_direct_return_title_chain(
                    base,
                    system_dialog,
                    "menu-pump-run-hook",
                )
            };
        }
    }
}
