use super::*;

// Nothing in this crate presses a button on a `CS::MessageBoxDialog` for the player; the builder
// hook only captures. A pre-world box in a default build is nulled at the builder by the
// `product_autoload_enabled() && (!in_world || switch_active)` arm of `msgbox_builder_hook`.
// `tests/no_message_box_is_answered.rs` pins it.

/// Install the startup-popup capture hook once (minhook on the MessageBoxDialog builder
/// 0x140928c00). The builder hook captures each created MessageBoxDialog into
/// CONNECTION_ERROR_DIALOG, which the startup-modal blocking oracle and the save-flow confirm
/// poll read. Nothing in this crate answers a captured dialog. Idempotent; safe to call every
/// frame from the game task until it succeeds.
pub(crate) fn install_auto_accept_hook() {
    if AUTO_ACCEPT_INSTALLED.load(Ordering::SeqCst) != AUTO_ACCEPT_NOT_INSTALLED {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "auto-accept: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(builder_addr) = game_rva_for_hook(MSGBOX_BUILDER_RVA) else {
        append_autoload_debug(format_args!("auto-accept: failed to resolve builder rva"));
        return;
    };
    match unsafe {
        MhHook::new(
            builder_addr as *mut c_void,
            msgbox_builder_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            MSGBOX_BUILDER_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "auto-accept: queue_enable builder failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    AUTO_ACCEPT_INSTALLED.store(AUTO_ACCEPT_INSTALLED_YES, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "auto-accept: hooked MessageBoxDialog builder 0x{builder_addr:x} (capture only -- no button is pressed)"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "auto-accept: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "auto-accept: MhHook::new builder failed: {status:?}"
        )),
    }
}

/// Diagnostic gate (GAME_DIR file `er-quickload-grsysmsg-log.txt` or `ER_QUICKLOAD_GRSYSMSG_LOG=1`):
/// arm the GR_System_Message id-logger so a probe can name which messages the menu-open
/// MessageBoxDialogs carry.
pub(crate) fn grsysmsg_log_enabled() -> bool {
    matches!(
        std::env::var("ER_QUICKLOAD_GRSYSMSG_LOG").as_deref(),
        Ok("1")
    ) || game_directory_path()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("er-quickload-grsysmsg-log.txt")
        .exists()
}

pub(crate) use er_telemetry_core::counters::GR_SYSMSG_LOG_COUNT;
pub(crate) use er_telemetry_core::counters::GR_SYSMSG_LOG_INSTALLED;
pub(crate) use er_telemetry_core::counters::GR_SYSMSG_LOG_ORIG;
/// `CS::GetGR_System_Message` (2.7.2.0 entry 0x140764050): `MenuString* (rcx=out, edx=int messageId)`.
/// It loads L"GR_System_Message"+L"SM" and calls `MsgRepository::GetAndFormat` (0x1407646d0) with
/// the id in edx. Not the nearby 2.7.2.0 0x140764130, which is GetTextEmbedImageName (id += 900
/// (+0x384), reads the FMG repo global [0x143d84588]); hooking that one never saw id 401106.
pub(crate) const GR_SYSTEM_MESSAGE_RVA: u32 = er_game_base::rva::GR_SYSTEM_MESSAGE_RVA as u32;
pub(crate) const GR_SYSMSG_LOG_MAX: usize = 64;

/// GR_System_Message ids the game fetches when it builds a "save data is corrupted" dialog (verified
/// from menu.msgbnd GR_System_Message_win64.fmg). 4191/4192/4193/401106 = "Failed to save game --
/// save data is corrupted"; 401721 = "Failed to load save data -- corrupted"; 401107 = "delete
/// corrupted data and create a new save?". Seeing one in GetGR_System_Message is the memory-read
/// semaphore for the corrupted-save popup.
pub(crate) const CORRUPTED_SAVE_MSG_IDS: &[i32] = &[4191, 4192, 4193, 401106, 401107, 401721];
pub(crate) const CORRUPTED_SAVE_LOAD_FAILED_MSG_IDS: &[i32] = &[401721];
/// The corrupted-save message id last seen (0 = none). Exposed as `oracle_corrupted_save_seen_id`.
pub(crate) static CORRUPTED_SAVE_SEEN_ID: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(0);
/// More specific load-failure corrupted-save id last seen (currently 401721 only).
pub(crate) static CORRUPTED_SAVE_LOAD_FAILED_SEEN_ID: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(0);
pub(crate) static CORRUPTED_SAVE_SEEN_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::CORRUPTED_SAVE_SEEN_COUNT;

/// Diagnostic detour for GetGR_System_Message 0x140764050. After the main menu opens (skipping the
/// boot-time flood), logs each message id (`edx`) and first game caller RVA, capped. Ids map 1:1 to
/// GR_System_Message_win64 (e.g. 4101 "Cannot connect to network", 4102 "connection to game server
/// lost", 4190 "network error", 70000 save-data notice, 4191 "Failed to save game"). Read-only
/// passthrough.
pub(crate) unsafe extern "system" fn gr_sysmsg_log_hook(
    rcx: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) -> usize {
    // The corrupted-save check runs regardless of the menu-open gate below.
    let msg_id_now = (rdx & 0xffff_ffff) as i32;
    if CORRUPTED_SAVE_MSG_IDS.contains(&msg_id_now) {
        let caller_rva = trace_first_game_caller_rva();
        CORRUPTED_SAVE_SEEN_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
        CORRUPTED_SAVE_SEEN_COUNT.fetch_add(1, Ordering::SeqCst);
        if CORRUPTED_SAVE_LOAD_FAILED_MSG_IDS.contains(&msg_id_now) {
            CORRUPTED_SAVE_LOAD_FAILED_SEEN_ID.store(msg_id_now, Ordering::SeqCst);
        }
        if CORRUPTED_SAVE_SEEN_ID.swap(msg_id_now, Ordering::SeqCst) != msg_id_now {
            let kind = if CORRUPTED_SAVE_LOAD_FAILED_MSG_IDS.contains(&msg_id_now) {
                "load-failed-corrupted"
            } else {
                "save/write-corrupted"
            };
            append_autoload_debug(format_args!(
                "save-override: CORRUPTED-SAVE SEMAPHORE -- kind={kind} GetGR_System_Message id={msg_id_now} caller_rva=0x{caller_rva:x}; native text id says save data is corrupted"
            ));
        }
    }
    if TFC_AUTO_MENU_OPENED.load(Ordering::SeqCst) != 0 {
        let n = GR_SYSMSG_LOG_COUNT.fetch_add(1, Ordering::SeqCst);
        if n < GR_SYSMSG_LOG_MAX {
            let msg_id = (rdx & 0xffff_ffff) as i32;
            let caller_rva = trace_first_game_caller_rva();
            append_autoload_debug(format_args!(
                "grsysmsg #{n}: id={msg_id} caller_rva=0x{caller_rva:x} out=0x{rcx:x}"
            ));
        }
    }
    let orig = GR_SYSMSG_LOG_ORIG.load(Ordering::SeqCst);
    if orig == TITLE_OWNER_SCAN_START_ADDRESS {
        return TITLE_OWNER_SCAN_START_ADDRESS;
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    unsafe { f(rcx, rdx, r8, r9) }
}

/// Install the GR_System_Message id-logger once (MinHook on 0x140764050), mirroring the auto-accept
/// builder-hook precedent. Caller-gated by `grsysmsg_log_enabled()`.
pub(crate) fn install_gr_sysmsg_log_hook() {
    if GR_SYSMSG_LOG_INSTALLED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        != TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "grsysmsg-log: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(GR_SYSTEM_MESSAGE_RVA) else {
        append_autoload_debug(format_args!("grsysmsg-log: failed to resolve rva"));
        return;
    };
    match unsafe { MhHook::new(addr as *mut c_void, gr_sysmsg_log_hook as *mut c_void) } {
        Ok(hook) => {
            GR_SYSMSG_LOG_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "grsysmsg-log: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    append_autoload_debug(format_args!(
                        "grsysmsg-log: hooked GetGR_System_Message 0x{addr:x} (log id+caller after menu-open)"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "grsysmsg-log: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => {
            append_autoload_debug(format_args!("grsysmsg-log: MhHook::new failed: {status:?}"))
        }
    }
}

/// CS::NetworkCheckJob::Run RVA (2.7.2.0 entry 0x140822640). Signature
/// `MenuJobResult*(rcx=job, rdx=MenuJobResult* result, r8=FD4Time*)`. Entry prologue
/// (push rbp/rsi/rdi/r14/r15; lea rbp; sub rsp) is a clean MinHook target (disasm-verified).
pub(crate) const NETWORK_CHECK_JOB_RUN_RVA: u32 = 0x822640;
/// `FD4::FD4TimeTemplate<float>::vftable` (2.7.2.0 0x1429cde48) -- the value Run's common-return path
/// writes to `*(param_3)` in every leaf (RVA read from the deobf disasm of the clean leaf).
pub(crate) const FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA: usize =
    er_game_base::rva::FD4_TIME_TEMPLATE_FLOAT_VTABLE_RVA;
/// `MenuJobState::Continue` (the no-modal result), verified from the deobf clean leaf (`lea edx,[r8+1]`).
pub(crate) const MENU_JOB_STATE_CONTINUE: i32 = 1;

/// The boot-progress view's menu-open milestone (fires within ~10ms of the title-accept-byte
/// menu-open on the product path).
pub(crate) use er_telemetry_core::counters::NETWORK_CHECK_SHORTCIRCUIT_COUNT;
pub(crate) use er_telemetry_core::counters::NETWORK_CHECK_SHORTCIRCUIT_INSTALLED;

/// `CS::NetworkCheckJob::Run` is a title-flow MenuJob the TitleTopDialog registrar chains at
/// menu-open. Offline, its Steam-holder check (1.16.1 dump FUN_140cab320: all 3 holders
/// field@0x10==2) and EOS check (1.16.1 dump FUN_140ddfb90) never pass, and every leaf but one
/// builds a GR_System_Message MessageBoxDialog; that one does `MenuJobResult::SetResult(Continue)`
/// (decompile-verified). This detour is that leaf, replicating both outputs (the result and the
/// FD4Time vtable) without calling the original. Armed only when offline is forced, so an online
/// (Seamless Co-op) check is untouched.
pub(crate) unsafe extern "system" fn network_check_job_run_hook(
    rcx: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let result = rdx;
    // Always Continue, never held: holding this job stalls the title-flow check chain, so the
    // save-data ShowProgressJob (the boot ProfileSummary read) never runs and the autoload starts a
    // new game. Portrait-capture timing is held downstream by `portrait_render_window`.
    let state = MENU_JOB_STATE_CONTINUE;
    // MenuJobResult::SetResult(result, state, 0): state @ +0 (i32), field1 @ +4 (i32). The native
    // SetResult 0x1407aa510 only writes these two fields, so replicate inline. Readability-guarded.
    if result > null && unsafe { safe_read_usize(result) }.is_some() {
        unsafe {
            *(result as *mut i32) = state;
            *((result + 4) as *mut i32) = 0;
        }
    }
    // param_3->base._vfptr = FD4::FD4TimeTemplate<float>::vftable (Run's common-return sets this).
    if let Ok(base) = game_module_base()
        && r8 > null
        && unsafe { safe_read_usize(r8) }.is_some()
    {
        // `game_data_addr` answers 0 off 2.7.2.0; storing it would leave a null vptr the engine
        // later calls through, so the field keeps its native value.
        let vftable = er_game_base::mem::game_data_addr(
            base,
            FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA,
            "FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA",
        );
        if vftable != null {
            unsafe { *(r8 as *mut usize) = vftable };
        }
    }
    if NETWORK_CHECK_SHORTCIRCUIT_COUNT.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst) == null {
        append_autoload_debug(format_args!(
            "network-check-shortcircuit: forced CS::NetworkCheckJob::Run -> MenuJobResult(Continue) result=0x{rdx:x} fd4time=0x{r8:x} -- no GR_System_Message modal enqueued (offline)"
        ));
    }
    let _ = (rcx, r9);
    result
}

/// Install the NetworkCheckJob::Run short-circuit once (MinHook on 0x140822640), mirroring the
/// auto-accept builder-hook precedent. Must arm before menu-open; caller-gated (offline only).
pub(crate) fn install_network_check_shortcircuit_hook() {
    if NETWORK_CHECK_SHORTCIRCUIT_INSTALLED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        != TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "network-check-shortcircuit: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(NETWORK_CHECK_JOB_RUN_RVA) else {
        append_autoload_debug(format_args!(
            "network-check-shortcircuit: failed to resolve rva"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            network_check_job_run_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "network-check-shortcircuit: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    append_autoload_debug(format_args!(
                        "network-check-shortcircuit: hooked CS::NetworkCheckJob::Run 0x{addr:x} -- offline modal suppression armed"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "network-check-shortcircuit: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "network-check-shortcircuit: MhHook::new failed: {status:?}"
        )),
    }
}

/// CS::ShowProgressJob::Run RVA (2.7.2.0 entry 0x140835e60, clean prologue disasm-verified).
/// Signature `MenuJobResult*(rcx=ShowProgressJob, rdx=MenuJobResult* result, r8=FD4Time*)` --
/// Identical to NetworkCheckJob::Run.
pub(crate) const SHOW_PROGRESS_JOB_RUN_RVA: u32 = 0x835e60;
/// `MenuJobState::Success` (=2; Continue=1). Verified from 1.16.1 dump FUN_1407a7340's `SetResult(.,Success,0)`
/// clean leaf (deobf `lea edx,[r8+2]`). A passing check returns Success -> `ShouldContinue` (state>1)
/// true -> ShowProgressJob::Run propagates it -> flow advances (no modal). Forcing Continue(1) would
/// loop the timed job; Success(2) completes it cleanly.
pub(crate) const MENU_JOB_STATE_SUCCESS: i32 = 2;

pub(crate) use er_telemetry_core::counters::SHOW_PROGRESS_SHORTCIRCUIT_COUNT;
pub(crate) use er_telemetry_core::counters::SHOW_PROGRESS_SHORTCIRCUIT_INSTALLED;
/// Original CS::ShowProgressJob::Run trampoline, so the save-data progressType reaches its real
/// delegate: the boot ProfileSummary read (SLLoadSession -> ER0000.sl2). Suppressing it leaves an
/// empty profile and the privacy-policy prompt.
pub(crate) static SHOW_PROGRESS_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
/// ShowProgressJob progressType at [job+0x18] (RE-confirmed). 10 = save-data check/load (must run its
/// delegate); 20=network, 30/31=sign-in, 60=login (offline-modal types we still short-circuit).
pub(crate) const SHOW_PROGRESS_TYPE_OFFSET: usize = 0x18;
pub(crate) const SHOW_PROGRESS_SAVE_TYPE: u32 =
    er_title_flow::boot_hold::SHOW_PROGRESS_SAVE_CHECK_TYPE;
pub(crate) use er_telemetry_core::counters::SHOW_PROGRESS_TYPE_LOGGED;

/// Clean-title active-save-slot override for the System-Quit->Load-Profile switch.
///
/// The clean-title reload is the game's most-recent Continue: the ShowProgressJob save-data delegate
/// writes the most-recent slot to GameMan+0xac0 and the reload deserializes 0xac0 in the same
/// game-task tick (2026-07-02: picked slot 4, ac0 re-derived to 5, loaded slot 5's character). So
/// this runs right after the delegate, before the load. Only with the old world torn down, where
/// ac0 no longer selects the slot the return-title quit-save writes. No save-file mutation.
pub(crate) unsafe fn system_quit_repoint_active_slot_at_clean_title(source: &str) {
    if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        < SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
    {
        return;
    }
    let picked = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
    if picked == usize::MAX {
        return;
    }
    let picked = picked as i32;
    if picked < 0 {
        return;
    }
    // With the old world up, ac0 selects the slot the pending quit-save writes.
    if unsafe { PlayerIns::local_player_mut() }.is_ok() {
        return;
    }
    let Ok(_base) = game_module_base() else {
        return;
    };
    let gm = game_man_ptr_or_null();
    if gm == TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    let ac0_before = unsafe { safe_read_i32(gm + FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET) }
        .unwrap_or(OWN_STEPPER_SLOT_NONE);
    if ac0_before == picked {
        return;
    }
    let set_save_slot: unsafe extern "system" fn(i32) = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(
                FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
                "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    unsafe { set_save_slot(picked) };
    let ac0_after = unsafe { safe_read_i32(gm + FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET) }
        .unwrap_or(OWN_STEPPER_SLOT_NONE);
    append_autoload_debug(format_args!(
        "system-quit-quickload: [{source}] DETERMINISTIC clean-title active-slot override ac0 {ac0_before}->{ac0_after} via set_save_slot({picked}) -- applied after the native most-recent derivation, before the reload deserialize, so the reload loads the PICKED slot"
    ));
}

/// `CS::ShowProgressJob::Run` (2.7.2.0 0x140835e60) is the shared Run for the title-flow check steps
/// (save=10/network=20/sign-in=30,31/login=60) chained at menu-open. Each runs a check delegate
/// (job+0x20, slot +0x10); offline the delegate fails and the pump enqueues a GR_System_Message box.
/// The save step goes to the original (or is held while a save pick is pending); every other step
/// exits Success with the FD4Time vtable, skipping the delegate. Offline-gated.
pub(crate) unsafe extern "system" fn show_progress_job_run_hook(
    rcx: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let result = rdx;
    // progressType at [job+0x18], low 32 bits.
    let ptype = if rcx > null {
        unsafe { safe_read_usize(rcx + SHOW_PROGRESS_TYPE_OFFSET) }
            .map(|v| (v & 0xffff_ffff) as u32)
    } else {
        None
    };
    let raw10 = if rcx > null {
        unsafe { safe_read_usize(rcx + 0x10) }
    } else {
        None
    };
    let d = SHOW_PROGRESS_TYPE_LOGGED.fetch_add(1, Ordering::SeqCst);
    if d < 16 {
        append_autoload_debug(format_args!(
            "show-progress: progressType[+0x18]={ptype:?} field[+0x10]={raw10:x?} result=0x{rdx:x} (save_type={SHOW_PROGRESS_SAVE_TYPE})"
        ));
    }
    if ptype == Some(SHOW_PROGRESS_SAVE_TYPE) {
        // Missing-save hold: Continue every frame until a save is picked. The title-flow
        // FixOrderJobSequence waits at the save check with no thread frozen, so the DLL-drawn
        // overlay picker (`save_picker_overlay.rs`) keeps reading input and drawing. The pick
        // installs the save redirect, and the next frame passes through to the delegate.
        if er_title_flow::boot_hold::should_hold_save_check(ptype, missing_save_selection_pending())
        {
            if result > null && unsafe { safe_read_usize(result) }.is_some() {
                unsafe {
                    *(result as *mut i32) = MENU_JOB_STATE_CONTINUE;
                    *((result + 4) as *mut i32) = 0;
                }
            }
            if let Ok(base) = game_module_base()
                && r8 > null
                && unsafe { safe_read_usize(r8) }.is_some()
            {
                // Never store `game_data_addr`'s off-build 0 as a vptr.
                let vftable = er_game_base::mem::game_data_addr(
                    base,
                    FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA,
                    "FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA",
                );
                if vftable != null {
                    unsafe { *(r8 as *mut usize) = vftable };
                }
            }
            if d < 16 || d.is_power_of_two() {
                append_autoload_debug(format_args!(
                    "show-progress: HOLD save-data progressType {SHOW_PROGRESS_SAVE_TYPE} (CONTINUE) -- overlay save picker pending; boot bar held at SAVE_CHECK"
                ));
            }
            let _ = (rcx, r9);
            return result;
        }
        let orig = SHOW_PROGRESS_ORIG.load(Ordering::SeqCst);
        if orig != HOOK_ORIGINAL_UNSET {
            if d < 16 {
                append_autoload_debug(format_args!(
                    "show-progress: PASS-THROUGH save-data progressType {SHOW_PROGRESS_SAVE_TYPE} -> original delegate (boot ProfileSummary read fires)"
                ));
            }
            let call: unsafe extern "system" fn(usize, usize, usize, usize) -> usize = unsafe {
                std::mem::transmute::<
                    usize,
                    unsafe extern "system" fn(usize, usize, usize, usize) -> usize,
                >(orig)
            };
            let ret = unsafe { call(rcx, rdx, r8, r9) };
            // After the delegate's most-recent derivation into GameMan+0xac0, before the load.
            unsafe { system_quit_repoint_active_slot_at_clean_title("show-progress-delegate") };
            return ret;
        }
    }
    if result > null && unsafe { safe_read_usize(result) }.is_some() {
        unsafe {
            *(result as *mut i32) = MENU_JOB_STATE_SUCCESS;
            *((result + 4) as *mut i32) = 0;
        }
    }
    if let Ok(base) = game_module_base()
        && r8 > null
        && unsafe { safe_read_usize(r8) }.is_some()
    {
        // Never store `game_data_addr`'s off-build 0 as a vptr.
        let vftable = er_game_base::mem::game_data_addr(
            base,
            FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA,
            "FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA",
        );
        if vftable != null {
            unsafe { *(r8 as *mut usize) = vftable };
        }
    }
    if SHOW_PROGRESS_SHORTCIRCUIT_COUNT.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst) == null {
        append_autoload_debug(format_args!(
            "show-progress-shortcircuit: forced CS::ShowProgressJob::Run -> MenuJobResult(Success) result=0x{rdx:x} fd4time=0x{r8:x} -- offline title-flow check modal(s) suppressed at the shared chokepoint"
        ));
    }
    let _ = (rcx, r9);
    result
}

/// Install the ShowProgressJob::Run short-circuit once (MinHook on 0x140835e60). Must arm before
/// menu-open; caller-gated (offline only).
pub(crate) fn install_show_progress_shortcircuit_hook() {
    if SHOW_PROGRESS_SHORTCIRCUIT_INSTALLED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        != TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "show-progress-shortcircuit: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(SHOW_PROGRESS_JOB_RUN_RVA) else {
        append_autoload_debug(format_args!(
            "show-progress-shortcircuit: failed to resolve rva"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            show_progress_job_run_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            // Before enabling: the save-data progressType calls through it.
            SHOW_PROGRESS_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "show-progress-shortcircuit: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    append_autoload_debug(format_args!(
                        "show-progress-shortcircuit: hooked CS::ShowProgressJob::Run 0x{addr:x} -- save-type passthrough + offline-check modal suppression armed"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "show-progress-shortcircuit: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "show-progress-shortcircuit: MhHook::new failed: {status:?}"
        )),
    }
}

// ---- Missing-save picker: hold the title at press-any-button until the pick ----
// The native title auto-opens its menu ~25-38s into a parked press-any-button boot (the sign-in
// flow timing out chains the menu-open check steps). Opened before a save is picked, the
// Continue/Load rows build against an empty ProfileSummary and stay disabled. So
// `TitleTopDialog::open_menu` is suppressed while `missing_save_selection_pending()`, and the
// post-pick accept-byte flow opens it fresh; otherwise a pass-through.
pub(crate) use er_telemetry_core::counters::TITLE_OPEN_MENU_SUPPRESS_INSTALLED;
pub(crate) static TITLE_OPEN_MENU_SUPPRESS_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::TITLE_OPEN_MENU_SUPPRESSED_COUNT;
pub(crate) use er_telemetry_core::counters::{
    TITLE_OPEN_MENU_PASSTHROUGH_AFTER_SUPPRESS_COUNT, TITLE_OPEN_MENU_PASSTHROUGH_COUNT,
};

pub(crate) unsafe extern "system" fn title_open_menu_suppress_hook(
    rcx: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) -> usize {
    if er_title_flow::boot_hold::should_suppress_title_open_menu(missing_save_selection_pending()) {
        let n = TITLE_OPEN_MENU_SUPPRESSED_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 || n.is_power_of_two() {
            append_autoload_debug(format_args!(
                "title-open-menu: SUPPRESSED native open_menu #{n} while missing-save picker pending (dialog=0x{rcx:x}) -- menu must build post-pick with the save present"
            ));
        }
        return 0;
    }
    // A pass-through counted after a suppression shows the title re-issues `open_menu` on its own,
    // so a suppressed request is deferred, not lost.
    let suppressed = TITLE_OPEN_MENU_SUPPRESSED_COUNT.load(Ordering::SeqCst);
    let n = TITLE_OPEN_MENU_PASSTHROUGH_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    // The a40 edge as an event: `dialog+0xa40` is set inside `open_menu` and cleared by the next
    // `TitleTopDialog::update`, which can be shorter than one game-task tick, and a tick that misses
    // it re-arms the accept byte and loops at press-any-button (measured 2026-09-05:
    // `title_open_menu_passthrough_count=1`, `menu_opened_latch=0`). Only pass-throughs latch.
    if OWN_STEPPER_MENU_OPENED
        .compare_exchange(
            OWN_STEPPER_MENU_OPENED_NO,
            OWN_STEPPER_CALL_INC,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_ok()
    {
        append_autoload_debug(format_args!(
            "title-open-menu: LATCHED menu-opened from the native open_menu pass-through (dialog=0x{rcx:x}) -- the a40 edge as an event, so a game-task tick that misses the transient a40 window no longer re-arms the accept byte forever"
        ));
    }
    let after = if suppressed > 0 {
        Some(TITLE_OPEN_MENU_PASSTHROUGH_AFTER_SUPPRESS_COUNT.fetch_add(1, Ordering::SeqCst) + 1)
    } else {
        None
    };
    if n == 1 || n.is_power_of_two() || after == Some(1) {
        append_autoload_debug(format_args!(
            "title-open-menu: PASS-THROUGH native open_menu #{n} (dialog=0x{rcx:x}) suppressed_so_far={suppressed} after_suppress={} -- the native title is building its menu now",
            after.unwrap_or(0)
        ));
    }
    let orig = TITLE_OPEN_MENU_SUPPRESS_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return 0;
    }
    let call: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    unsafe { call(rcx, rdx, r8, r9) }
}

/// Install the `TitleTopDialog::open_menu` suppression detour once (MinHook on 0x1409b3be0). Must arm
/// before the native auto-menu-open (~+38s). Harmless when no picker is pending (pass-through).
pub(crate) fn install_title_open_menu_suppress_hook() {
    if TITLE_OPEN_MENU_SUPPRESS_INSTALLED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        != TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "title-open-menu-suppress: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(base) = game_module_base() else {
        append_autoload_debug(format_args!(
            "title-open-menu-suppress: failed to resolve module base"
        ));
        return;
    };
    let addr = base + TITLE_TOP_DIALOG_OPEN_MENU_RVA;
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            title_open_menu_suppress_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            TITLE_OPEN_MENU_SUPPRESS_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "title-open-menu-suppress: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    append_autoload_debug(format_args!(
                        "title-open-menu-suppress: hooked CS::TitleTopDialog::open_menu 0x{addr:x} -- native menu-open held while missing-save picker pending (rows build post-pick with the save present)"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "title-open-menu-suppress: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "title-open-menu-suppress: MhHook::new failed: {status:?}"
        )),
    }
}

/// Latch detour for the CS::SceneObjProxy ctor 0x14074ba00 (rcx=proxy[this], rdx=MenuWindow*,
/// r8/r9 forwarded). Disasm-verified: the ctor does `mov %rdx,%rbx` (0x14074ba20) then
/// `mov %rbx,0x20(%rsi)` (0x14074ba35), so the incoming RDX is the MenuWindow it stores at
/// proxy+0x20. The old MenuWindow/MenuWindowProxy vtable constants do not match it, so the trust
/// boundary is a heap-aligned rdx, and LATCHED_MENU_WINDOW takes the most recent one (the title's
/// host window is latched by the time STAGE2 runs). Otherwise a pure passthrough.
pub(crate) unsafe extern "system" fn scene_obj_proxy_ctor_hook(
    rcx: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) -> usize {
    const CANDIDATE_ALIGNED: usize = 0;
    const HEAP_LO: usize = 0x10000;
    const PTR_ALIGN_MASK: usize = 0x7;
    const SCENE_OBJ_PROXY_CTOR_LOG_MAX: usize = 32;
    const SCENE_OBJ_PROXY_CTOR_HIT_INC: usize = 1;
    pub(crate) use er_telemetry_core::counters::SCENE_OBJ_PROXY_CTOR_HITS;

    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let menu_window = rdx;
    let hit = SCENE_OBJ_PROXY_CTOR_HITS.fetch_add(SCENE_OBJ_PROXY_CTOR_HIT_INC, Ordering::SeqCst);
    let pvt = unsafe { safe_read_usize(menu_window) }.unwrap_or(null);
    if menu_window != null
        && menu_window >= HEAP_LO
        && (menu_window & PTR_ALIGN_MASK) == CANDIDATE_ALIGNED
    {
        LATCHED_MENU_WINDOW.store(menu_window, Ordering::SeqCst);
        if hit < SCENE_OBJ_PROXY_CTOR_LOG_MAX {
            append_autoload_debug(format_args!(
                "menuwindow-latch: 0x14074ba00 ACCEPT #{hit} rdx=0x{menu_window:x} first=0x{pvt:x} (engine-stored proxy+0x20 candidate)"
            ));
        }
    } else if hit < SCENE_OBJ_PROXY_CTOR_LOG_MAX {
        append_autoload_debug(format_args!(
            "menuwindow-latch: 0x14074ba00 REJECT #{hit} rdx=0x{menu_window:x} first=0x{pvt:x} (not heap-aligned)"
        ));
    }
    let orig = SCENE_OBJ_PROXY_CTOR_ORIG.load(Ordering::SeqCst);
    if orig == null {
        return null;
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    unsafe { f(rcx, rdx, r8, r9) }
}

#[allow(dead_code)] // Retained: Title-cover part B builder: the native wrapper RVA + telemetry wiring it encodes is the retained result, currently unwired.
pub(crate) unsafe fn build_profile_select_cover_job(
    base: usize,
    rdx: usize,
    r8: usize,
    caller_rva: usize,
    source: &str,
) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if base == null || base == 0 {
        return;
    }
    let mut cover_slot = null;
    let cover_builder: unsafe extern "system" fn(usize, usize, usize) -> usize = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(
                TITLE_CUSTOM_COVER_PROFILE_SELECT_WRAPPER_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_SELECT_WRAPPER_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    let cover_ret = unsafe { cover_builder((&raw mut cover_slot) as usize, rdx, r8) };
    let cover_job = cover_slot;
    TITLE_CUSTOM_COVER_PROFILE_SELECT_BUILDS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SELECT_LAST_RET.store(cover_ret, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SELECT_LAST_JOB.store(cover_job, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SELECT_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "title-cover-part-b: BUILT non-returned custom cover {TITLE_CUSTOM_COVER_PROFILE_SELECT_NAME} via 0x{:x} from {source} -> ret=0x{cover_ret:x} job=0x{cover_job:x}; dummy={TITLE_CUSTOM_COVER_DUMMY_PROFILE_SYMBOL} target={TITLE_CUSTOM_COVER_SYSTEX_TARGET} renderer={TITLE_CUSTOM_COVER_PROFILE_RENDERER_CLASS}",
        er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_SELECT_WRAPPER_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_SELECT_WRAPPER_RVA"
        ),
    ));
}

#[allow(dead_code)] // Retained: Title-cover part B builder: the native wrapper RVA + telemetry wiring it encodes is the retained result, currently unwired.
pub(crate) unsafe fn build_black_cover_job(
    base: usize,
    rdx: usize,
    caller_rva: usize,
    source: &str,
) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if base == null || base == 0 {
        return;
    }
    if TITLE_CUSTOM_COVER_BLACK_BUILDS.load(Ordering::SeqCst) != 0 {
        return;
    }
    let mut cover_slot = null;
    let cover_builder: unsafe extern "system" fn(usize, usize) -> usize = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(
                TITLE_CUSTOM_COVER_BLACK_WRAPPER_RVA,
                "TITLE_CUSTOM_COVER_BLACK_WRAPPER_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    let cover_ret = unsafe { cover_builder((&raw mut cover_slot) as usize, rdx) };
    let cover_job = cover_slot;
    TITLE_CUSTOM_COVER_BLACK_BUILDS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_BLACK_LAST_RET.store(cover_ret, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_BLACK_LAST_JOB.store(cover_job, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_BLACK_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "title-cover-part-b: BUILT non-returned custom black cover {TITLE_CUSTOM_COVER_BLACK_NAME} via 0x{:x} from {source} -> ret=0x{cover_ret:x} job=0x{cover_job:x}; will be pumped above native title/PAB jobs",
        er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_BLACK_WRAPPER_RVA,
            "TITLE_CUSTOM_COVER_BLACK_WRAPPER_RVA"
        ),
    ));
}

pub(crate) unsafe extern "system" fn title_pab_information_visual_hook(
    out_slot: usize,
    rdx: usize,
    r8: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let base = game_module_base().unwrap_or(null);
    let caller_rva = trace_first_game_caller_rva();
    let orig = TITLE_PAB_INFORMATION_VISUAL_ORIG.load(Ordering::SeqCst);
    let mut native_ret = out_slot;
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let native_wrapper: unsafe extern "system" fn(usize, usize, usize) -> usize =
            unsafe { std::mem::transmute(orig) };
        native_ret = unsafe { native_wrapper(out_slot, rdx, r8) };
    }
    let native_job = if out_slot != null {
        unsafe { safe_read_usize(out_slot) }.unwrap_or(null)
    } else {
        null
    };
    let native_window = if native_job != null {
        unsafe { safe_read_usize(native_job + 0x130) }.unwrap_or(null)
    } else {
        null
    };
    TITLE_PAB_INFORMATION_VISUAL_BUILDS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    TITLE_PAB_INFORMATION_VISUAL_LAST_JOB.store(native_job, Ordering::SeqCst);
    TITLE_PAB_INFORMATION_VISUAL_LAST_WINDOW.store(native_window, Ordering::SeqCst);
    TITLE_PAB_INFORMATION_VISUAL_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    // Its destructor then applies the strict owningMenuWindow lifetime predicate.
    masquerade_preserved_job_note(native_job);
    append_autoload_debug(format_args!(
        "title-cover-part-a: PRESERVED native {TITLE_PAB_INFORMATION_VISUAL_NAME} wrapper 0x{:x}; latched job=0x{native_job:x} window=0x{native_window:x} for PAB cover (out_slot=0x{out_slot:x} rdx=0x{rdx:x} r8=0x{r8:x} caller_rva=0x{caller_rva:x})",
        er_game_base::mem::game_data_addr(
            base,
            TITLE_NATIVE_MENU_VISUAL_TITLE_INFORMATION_RVA,
            "TITLE_NATIVE_MENU_VISUAL_TITLE_INFORMATION_RVA"
        ),
    ));
    native_ret
}

/// Detour for BeginTitle's `05_000_Title` visual wrapper (2.7.2.0 0x140820d20). Static RE shows the
/// wrapper constructs a CSScaleformLoadInfo with filename `05_000_Title` and calls factory
/// 0x1407ade30 to allocate/return a MenuWindowJob. The native job is preserved and only latched for
/// the render-only FadeIn suppressor, leaving TitleStep, FixOrderJobSequence, native Continue,
/// STEP_PlayGame and the resident-UI CSMenuMan+0x21 gate untouched.
pub(crate) unsafe extern "system" fn title_native_menu_visual_begin_title_hook(
    out_slot: usize,
    rdx: usize,
    r8: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let base = game_module_base().unwrap_or(null);
    let prev_out = if out_slot != null {
        unsafe { safe_read_usize(out_slot) }.unwrap_or(null)
    } else {
        null
    };
    let caller_rva = trace_first_game_caller_rva();
    TITLE_NATIVE_MENU_VISUAL_SUPPRESSED_BUILDS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_LAST_OUT_SLOT.store(out_slot, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_LAST_PREV_OUT.store(prev_out, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_LAST_ARG_RDX.store(rdx, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_LAST_ARG_R8.store(r8, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);

    let orig = TITLE_NATIVE_MENU_VISUAL_SUPPRESS_ORIG.load(Ordering::SeqCst);
    let mut native_ret = out_slot;
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let native_wrapper: unsafe extern "system" fn(usize, usize, usize) -> usize =
            unsafe { std::mem::transmute(orig) };
        native_ret = unsafe { native_wrapper(out_slot, rdx, r8) };
    }
    let native_job = if out_slot != null {
        unsafe { safe_read_usize(out_slot) }.unwrap_or(null)
    } else {
        null
    };
    let native_window = if native_job != null {
        unsafe { safe_read_usize(native_job + 0x130) }.unwrap_or(null)
    } else {
        null
    };
    TITLE_NATIVE_MENU_VISUAL_NATIVE_JOB.store(native_job, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_NATIVE_WINDOW.store(native_window, Ordering::SeqCst);
    // A set, not the single latch above: on the return-to-title rebuild the latch is overwritten
    // ~1ms before the stale job's ~MenuWindowJob runs.
    masquerade_preserved_job_note(native_job);
    append_autoload_debug(format_args!(
        "title-cover-part-b: independent 01_900_Black build disabled; prior pump proof stalled title flow (no completion epilogue)"
    ));

    append_autoload_debug(format_args!(
        "title-cover-part-a: PRESERVED native {TITLE_NATIVE_MENU_VISUAL_NAME} wrapper 0x{:x}/factory 0x{:x}; latched job=0x{native_job:x} window=0x{native_window:x} for render-only suppression (out_slot=0x{out_slot:x} prev=0x{prev_out:x} rdx=0x{rdx:x} r8=0x{r8:x} caller_rva=0x{caller_rva:x})",
        er_game_base::mem::game_data_addr(
            base,
            TITLE_NATIVE_MENU_VISUAL_BEGIN_TITLE_RVA,
            "TITLE_NATIVE_MENU_VISUAL_BEGIN_TITLE_RVA"
        ),
        er_game_base::mem::game_data_addr(
            base,
            TITLE_NATIVE_MENU_VISUAL_FACTORY_RVA,
            "TITLE_NATIVE_MENU_VISUAL_FACTORY_RVA"
        ),
    ));
    native_ret
}

pub(crate) unsafe fn force_hide_title_logo_surface(
    base: usize,
    logo: usize,
    requested_visible: usize,
    source: &str,
) {
    if base == TITLE_OWNER_SCAN_START_ADDRESS
        || base == 0
        || logo == 0
        || logo == TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    let orig = TITLE_LOGO_SET_VISIBLE_ORIG.load(Ordering::SeqCst);
    let target = if orig != 0 && orig != HOOK_ORIGINAL_UNSET {
        // A MinHook trampoline: not in the game image, nothing to resolve.
        orig
    } else {
        // Resolved, never raw: on 2.7.2.0 `TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA` is the thunk
        // (`add rcx,0x70; jmp ...` at 0x1409a7910), on another build the middle of an unrelated
        // function (the 1.17 boot crashed with RIP on the heap). Another build leaves the logo
        // visible.
        match er_game_base::game_build::resolve_game_address(
            base + TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA,
            "title-logo SetVisible",
        ) {
            Some(address) => address,
            None => {
                append_autoload_debug(format_args!(
                    "title-cover-part-a: SKIPPED hiding {TITLE_LOGO_BACK_VIEW_PARTS_NAME} via {source} -- SetVisible is refused on the running build (not 2.7.2.0; logo stays visible)"
                ));
                return;
            }
        }
    };
    // Forced hidden only while the cover suppresses title visuals; afterwards the game's own request
    // goes through (an ungated hide left a black screen for 72 minutes on 2026-09-03). The
    // condition and its measurements live in `title_visual_suppression_active`.
    let cover_released = !er_telemetry_core::counters::title_visual_suppression_active();
    let effective_visible = if cover_released {
        u8::try_from(requested_visible).unwrap_or(1)
    } else {
        0
    };
    let set_visible: unsafe extern "system" fn(usize, u8) =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize, u8)>(target) };
    unsafe { set_visible(logo, effective_visible) };
    if cover_released {
        // Not a forced hide.
        return;
    }
    let calls = TITLE_LOGO_GFX_HIDE_CALLS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        + OWN_STEPPER_CALL_INC;
    TITLE_LOGO_GFX_HIDE_LAST_LOGO.store(logo, Ordering::SeqCst);
    TITLE_LOGO_GFX_HIDE_LAST_CALLER_PHASE
        .store(OWN_STEPPER_PHASE.load(Ordering::SeqCst), Ordering::SeqCst);
    TITLE_LOGO_GFX_HIDE_LAST_REQUESTED_VISIBLE.store(requested_visible, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "title-cover-part-a: forced {TITLE_LOGO_BACK_VIEW_PARTS_NAME}/{TITLE_LOGO_RESOURCE_NAME} hidden via {source} logo=0x{logo:x} requested_visible={requested_visible} hide_calls={calls}"
    ));
}

pub(crate) unsafe extern "system" fn title_logo_set_visible_force_hidden_hook(
    logo: usize,
    visible: u8,
) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let base = game_module_base().unwrap_or(null);
    unsafe { force_hide_title_logo_surface(base, logo, visible as usize, "SetVisible detour") };
}

pub(crate) unsafe extern "system" fn title_logo_ctor_force_hidden_hook(
    logo: usize,
    resource: usize,
    param_3: usize,
    param_4: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let base = game_module_base().unwrap_or(null);
    let orig = TITLE_LOGO_CTOR_ORIG.load(Ordering::SeqCst);
    let ret = if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let original: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
            unsafe { std::mem::transmute(orig) };
        unsafe { original(logo, resource, param_3, param_4) }
    } else {
        logo
    };
    // Only while the cover owns the screen: this detour supplies its own `visible = 0`, which after
    // release would hide the logo on the title the player quits back to.
    if er_telemetry_core::counters::title_visual_suppression_active() {
        unsafe { force_hide_title_logo_surface(base, logo, 0, "ctor detour") };
    }
    ret
}

pub(crate) unsafe extern "system" fn title_top_start_login_hide_hook(
    dialog: usize,
    param_2: usize,
) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let base = game_module_base().unwrap_or(null);
    let orig = TITLE_TOP_START_LOGIN_HIDE_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let original: unsafe extern "system" fn(usize, usize) =
            unsafe { std::mem::transmute(orig) };
        unsafe { original(dialog, param_2) };
    }
    if base == null || dialog == null || dialog == TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    // The native start-login path just made the logo visible; only the cover may undo that.
    if !er_telemetry_core::counters::title_visual_suppression_active() {
        return;
    }
    let logo = dialog + TITLE_LOGO_BACK_VIEW_PARTS_AA8_OFFSET;
    if unsafe { safe_read_usize(logo) }.is_none() {
        return;
    }
    // Resolved for the reason given in `force_hide_title_logo_surface`.
    let Some(target) = er_game_base::game_build::resolve_game_address(
        base + TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA,
        "title-logo SetVisible (start-login)",
    ) else {
        return;
    };
    let set_visible: unsafe extern "system" fn(usize, u8) = unsafe { std::mem::transmute(target) };
    unsafe { set_visible(logo, 0) };
    let calls = TITLE_LOGO_GFX_HIDE_CALLS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        + OWN_STEPPER_CALL_INC;
    TITLE_LOGO_GFX_HIDE_LAST_DIALOG.store(dialog, Ordering::SeqCst);
    TITLE_LOGO_GFX_HIDE_LAST_LOGO.store(logo, Ordering::SeqCst);
    TITLE_LOGO_GFX_HIDE_LAST_CALLER_PHASE
        .store(OWN_STEPPER_PHASE.load(Ordering::SeqCst), Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "title-cover-part-a: hid {TITLE_LOGO_BACK_VIEW_PARTS_NAME}/{TITLE_LOGO_RESOURCE_NAME} after native TitleTopDialog start-login via 0x{:x} dialog=0x{dialog:x} logo=0x{logo:x} hide_calls={calls}",
        er_game_base::mem::game_data_addr(
            base,
            TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA,
            "TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA"
        ),
    ));
}
