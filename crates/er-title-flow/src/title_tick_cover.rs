/// Route one direct-file (picked / loose `save_file`) autoload tick, and give the native Continue
/// row a chance to become usable before deciding.
///
/// `refresh_direct_source_profile_summary` is idempotent and self-throttling. On the settled path
/// it watches the target slot's record for drift (two guarded reads and a hash of at most
/// seventeen UTF-16 units per tick), because the game's own boot `CS::ProfileSummary::Deserialize`
/// can overwrite the body-derived records after we write them. The decision is the pure
/// [`crate::autoload_route::title_autoload_route`], which carries the reasoning and the tests.
/// The default boot save has no usable native Continue row on this build, so it must take the same
/// verified full-read chain a picked save takes.
///
/// `product_continue` waits for `MENU_CONTINUE_ITEM`, whose latch requires a MenuWindowJob whose
/// docall matches `MENU_TITLE_CONTINUE_DOCALL_RVA` and whose accept predicate is
/// `MENU_ITEM_ACCEPT_NATIVE_RVA`. The 1.16.2 curated dump names both, and neither is a Continue row:
/// the docall is an adjustor thunk onto a function that constructs `CS::BackScreen` (the
/// `L"01_900_Black"` fade window, factory called only from `CSMenuManImp::Update`), and the accept
/// predicate is `GLOBAL_CSMenuMan != 0 && !busy(GLOBAL_CSMenuMan)`, stored by the generic
/// MenuWindowJob ctors. Measured 2026-09-05 21:32: 416/416 candidate observations idle,
/// `native_accept_hits = 0`, and the boot parked at the title until teardown.
///
/// `title_menu_action_ready` cannot rescue it either: the title's rows are reference-counted
/// `CS::MenuMemberFuncJob` nodes chained into a `FixOrderJobSequence` by the registrar
/// `0x1409b3be0` and owned by the menu manager -- they are not fields of the dialog, so
/// `scan_dialog_for_loadgame`'s bounded flat scan of the dialog object reports `hits=0` by
/// construction (measured, 1280 qwords, every tick).
///
/// Both guards are required. The summary must be real (the boot container repair makes it so),
/// because the full-read chain loads what the record describes. And the action node must be
/// absent, so that a build where the native row is identifiable keeps using it.
unsafe fn boot_default_needs_full_read(owner: usize, base: usize) -> bool {
    if direct_save_file_source_active() {
        return false;
    }
    if !boot_slot_summary_real() {
        return false;
    }
    unsafe { title_menu_action_ready(owner, base) }.is_none()
}

fn direct_source_autoload_route() -> crate::autoload_route::TitleAutoloadRoute {
    refresh_direct_source_profile_summary();
    crate::autoload_route::title_autoload_route(true, direct_source_slot_summary_real())
}

/// Must this direct-file tick run the title-time full read (submit/drain/deserialise at the title)?
///
/// Two ways in, and the second is not optional:
///
///   * the route says the native Continue row cannot be used -- no readable summary for the picked
///     slot, so the Continue path would sit on an empty profile forever;
///   * the full-read chain has already left `FULLREAD_PHASE_SUBMIT`, so it owns `FULLREAD_PHASE`
///     **and** the native slot-request register `GameMan+0xb78`. Diverting a chain mid-flight would
///     strand that register armed, and the in-game save manager services any `>= 0` request on the
///     first frames after world arrival -- a second full deserialize into the live world, which is
///     precisely what `fullread_disarm_slot_request` exists to prevent. Only a done exit of the
///     chain itself disarms it, so once it starts, it finishes.
fn direct_source_runs_title_full_read() -> bool {
    if FULLREAD_PHASE.load(Ordering::SeqCst) != FULLREAD_PHASE_SUBMIT {
        return true;
    }
    direct_source_autoload_route().deserialises_at_title()
}

/// Per-frame pump for the built LoadGame job. Runs from the recurring game task once `maybe_fire_tfc_continue` armed `TFC_DRAIN_JOB`. Calls
/// `ExecuteMenuJob(rcx = &job_slot, rdx = &FD4Time)` directly on our built job -- it invokes the job's
/// own `vtable[2]` (the LoadGame chain's Execute), advancing deser/world-stream, and zeroes the slot
/// when done (`ShouldContinue==false`). We pump our job (not the dialog's `+0x8` slot, which is not a
/// MenuJob and AV'd the queue-drain wrapper). Pure native call (no input). Stops on completion (slot
/// cleared), in-world, panic, or the tick cap. Every call is `catch_unwind`-guarded.
pub unsafe fn tfc_continue_drain_tick(base: usize, frame_delta: f32) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let job = TFC_DRAIN_JOB.load(Ordering::SeqCst);
    if job == 0 || job == null {
        return;
    }
    if IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES {
        TFC_DRAIN_JOB.store(0, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "tfc-drain: in-world reached -> stop pumping (load complete)"
        ));
        return;
    }
    let ticks = TFC_DRAIN_TICKS.fetch_add(1, Ordering::SeqCst) + 1;
    if ticks > TFC_DRAIN_TICK_CAP {
        TFC_DRAIN_JOB.store(0, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "tfc-drain: tick cap {TFC_DRAIN_TICK_CAP} hit -> stop pumping (job never completed)"
        ));
        return;
    }
    // FD4Time: ExecuteMenuJob reads only +0x8 (f32 delta). Pass a 16-byte buffer with the frame delta.
    let mut time: [u8; FD4_TIME_SIZE] = [0u8; FD4_TIME_SIZE];
    time[FD4_TIME_DELTA_8_OFFSET..FD4_TIME_DELTA_8_OFFSET + core::mem::size_of::<f32>()]
        .copy_from_slice(&frame_delta.to_le_bytes());
    let time_ptr = time.as_mut_ptr() as usize;
    // ExecuteMenuJob(rcx = &job_slot, rdx = &FD4Time): cur=*rcx; AtomicInc(cur+8); cur->vtable[2](...);
    // if done -> *rcx=0. Pass a local slot (job ptr persists in TFC_DRAIN_JOB across frames).
    let mut job_slot: usize = job;
    let slot_ptr = (&raw mut job_slot) as usize;
    let exec: unsafe extern "system" fn(usize, usize) = unsafe {
        std::mem::transmute(
            match title_fn(EXECUTE_MENU_JOB_RVA, "EXECUTE_MENU_JOB_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let exec_ret = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        exec(slot_ptr, time_ptr)
    }));
    if exec_ret.is_err() {
        TFC_DRAIN_JOB.store(0, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "tfc-drain: ExecuteMenuJob 0x{:x}(rcx=&job=0x{job:x}) PANICKED (caught) at tick {ticks} -> stop pumping",
            er_game_base::mem::game_data_addr(base, EXECUTE_MENU_JOB_RVA, "EXECUTE_MENU_JOB_RVA")
        ));
        return;
    }
    if job_slot == 0 {
        TFC_DRAIN_JOB.store(0, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "tfc-drain: job 0x{job:x} COMPLETED (slot cleared by ExecuteMenuJob) at tick {ticks} -> done pumping"
        ));
        return;
    }
    if ticks == 1 || ticks.is_multiple_of(OWN_LOAD_STREAM_LOG_INTERVAL as usize) {
        append_autoload_debug(format_args!(
            "tfc-drain: tick {ticks} ExecuteMenuJob(job=0x{job:x}) delta={frame_delta} (pumping)"
        ));
    }
}
/// Tap Confirm (inputmgr+0x90+0x3d, edge) to walk the natural flow:
/// press-any-button -> [confirm] -> connection-error modal -> [confirm] -> main menu.
/// Stops once the modal has been seen and is now gone, so we never confirm a main-menu item
/// (Continue = load most-recent = SetState(5) save-write risk). Pure observation of the post-modal
/// view. Uses the builder capture hook only to know when the modal is up.
pub fn auto_confirm_tap() {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let Ok(base) = game_module_base() else {
        return;
    };
    install_auto_accept_hook();
    let modal_now = CONNECTION_ERROR_DIALOG.load(Ordering::SeqCst) != null;
    if modal_now {
        AUTO_CONFIRM_MODAL_SEEN.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    let seen = AUTO_CONFIRM_MODAL_SEEN.load(Ordering::SeqCst) != null;
    if seen && !modal_now {
        // Past the modal -> stop tapping (do not confirm Continue on the main menu).
        return;
    }
    let inputmgr = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            SELECTBOT_INPUT_MANAGER_GLOBAL_RVA,
            "SELECTBOT_INPUT_MANAGER_GLOBAL_RVA",
        ))
    }
    .unwrap_or(null);
    if inputmgr == null {
        return;
    }
    let frame = AUTO_CONFIRM_FRAME.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst) as u64;
    if frame % AUTO_CONFIRM_CYCLE_FRAMES < AUTO_CONFIRM_SET_FRAMES {
        unsafe {
            *((inputmgr + INPUTMGR_BITMAP_90_OFFSET + MENU_EVENT_CONFIRM_3D) as *mut u8) |=
                MENU_EVENT_PRESSED_BIT;
        }
    }
    if frame % AUTO_CONFIRM_LOG_INTERVAL == null as u64 {
        append_autoload_debug(format_args!(
            "auto-confirm: tap frame={frame} modal_now={modal_now} seen={seen} inputmgr=0x{inputmgr:x}"
        ));
    }
}
pub unsafe fn title_press_button_component_ready(
    dialog: usize,
    base: usize,
) -> Option<TitlePressButtonComponent> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let proxy = dialog + TITLE_PRESS_START_SCENE_PROXY_B78_OFFSET;
    let proxy_vt = unsafe { safe_read_usize(proxy) }.unwrap_or(null);
    if proxy_vt
        != er_game_base::mem::game_data_addr(
            base,
            SCENE_OBJ_PROXY_VTABLE_RVA,
            "SCENE_OBJ_PROXY_VTABLE_RVA",
        )
    {
        return None;
    }
    let context =
        unsafe { safe_read_usize(proxy + SCENE_OBJ_PROXY_CONTEXT_20_OFFSET) }.unwrap_or(null);
    if context == null {
        return None;
    }
    Some(TitlePressButtonComponent { proxy, context })
}
pub unsafe fn title_dialog_state(dialog: usize, base: usize) -> TitleDialogState {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let sm = dialog + TITLE_TOP_DIALOG_STATE_MACHINE_A60_OFFSET;
    let is_in_state: unsafe extern "system" fn(usize, usize) -> u8 = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_TOP_DIALOG_IS_IN_STATE_RVA,
                "TITLE_TOP_DIALOG_IS_IN_STATE_RVA",
            ) {
                Some(address) => address,
                None => {
                    return TitleDialogState {
                        in_loop: false,
                        in_textfadeout: false,
                        menu_opened_latch: TITLE_OWNER_SCAN_START_ADDRESS,
                    };
                }
            },
        )
    };
    let in_loop = unsafe {
        is_in_state(
            sm,
            er_game_base::mem::game_data_addr(
                base,
                TITLE_STATE_DESC_LOOP_RVA,
                "TITLE_STATE_DESC_LOOP_RVA",
            ),
        )
    } != OWN_STEPPER_FALSE;
    let in_textfadeout = unsafe {
        is_in_state(
            sm,
            er_game_base::mem::game_data_addr(
                base,
                TITLE_STATE_DESC_TEXTFADEOUT_RVA,
                "TITLE_STATE_DESC_TEXTFADEOUT_RVA",
            ),
        )
    } != OWN_STEPPER_FALSE;
    let menu_opened_latch =
        unsafe { safe_read_usize(dialog + TITLE_TOP_DIALOG_MENU_OPENED_A40_OFFSET) }
            .map(|v| v & TITLE_TOP_DIALOG_LATCH_BYTE_MASK)
            .unwrap_or(null);
    TitleDialogState {
        in_loop,
        in_textfadeout,
        menu_opened_latch,
    }
}
pub unsafe fn title_boot_ready(owner: usize, base: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let committed = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }
        .unwrap_or(TITLE_STATE_OWNER_GONE);
    let requested = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_OFFSET) }
        .unwrap_or(TITLE_STATE_OWNER_GONE);
    let table =
        unsafe { safe_read_usize(owner + TITLE_OWNER_INSTANCE_TABLE_OFFSET) }.unwrap_or(null);
    let session = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            BEGIN_LOGO_SESSION_SINGLETON_RVA,
            "BEGIN_LOGO_SESSION_SINGLETON_RVA",
        ))
    }
    .unwrap_or(null);
    let dialog =
        unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(null);
    let dialog_vt = if dialog != null {
        unsafe { safe_read_usize(dialog) }.unwrap_or(null)
    } else {
        null
    };
    if committed != TITLE_STEP_MENU_JOB_WAIT
        || requested != TITLE_STEP_MENU_JOB_WAIT
        || table
            != er_game_base::mem::game_data_addr(
                base,
                INNER_TITLE_STATE_TABLE_RVA,
                "INNER_TITLE_STATE_TABLE_RVA",
            )
        || session == null
        || dialog_vt
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_VTABLE_RVA,
                "TITLE_TOP_DIALOG_VTABLE_RVA",
            )
        || unsafe { title_press_button_component_ready(dialog, base) }.is_none()
    {
        return false;
    }
    let sm = dialog + TITLE_TOP_DIALOG_STATE_MACHINE_A60_OFFSET;
    let is_in_state: unsafe extern "system" fn(usize, usize) -> u8 = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_TOP_DIALOG_IS_IN_STATE_RVA,
                "TITLE_TOP_DIALOG_IS_IN_STATE_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let in_loop = unsafe {
        is_in_state(
            sm,
            er_game_base::mem::game_data_addr(
                base,
                TITLE_STATE_DESC_LOOP_RVA,
                "TITLE_STATE_DESC_LOOP_RVA",
            ),
        )
    } != OWN_STEPPER_FALSE;
    let in_textfadeout = unsafe {
        is_in_state(
            sm,
            er_game_base::mem::game_data_addr(
                base,
                TITLE_STATE_DESC_TEXTFADEOUT_RVA,
                "TITLE_STATE_DESC_TEXTFADEOUT_RVA",
            ),
        )
    } != OWN_STEPPER_FALSE;
    in_loop || in_textfadeout
}
pub unsafe fn title_scheduler_ready(owner: usize, base: usize) -> bool {
    unsafe { title_boot_ready(owner, base) }
}
pub unsafe fn product_core_autoload_ready(
    owner: usize,
    base: usize,
    gm: usize,
    slot: i32,
) -> Option<ProductCoreAutoloadReady> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if slot < OWN_STEPPER_SLOT_ZERO || gm == null {
        return None;
    }
    let committed = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }
        .unwrap_or(TITLE_STATE_OWNER_GONE);
    let requested = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_OFFSET) }
        .unwrap_or(TITLE_STATE_OWNER_GONE);
    let table =
        unsafe { safe_read_usize(owner + TITLE_OWNER_INSTANCE_TABLE_OFFSET) }.unwrap_or(null);
    let session = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            BEGIN_LOGO_SESSION_SINGLETON_RVA,
            "BEGIN_LOGO_SESSION_SINGLETON_RVA",
        ))
    }
    .unwrap_or(null);
    let game_data_man = game_data_man_ptr_or_null();
    let profile_summary = if game_data_man != null {
        unsafe { safe_read_usize(game_data_man + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(null)
    } else {
        null
    };
    let iodev = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            IODEV_GLOBAL_RVA,
            "IODEV_GLOBAL_RVA",
        ))
    }
    .unwrap_or(null);
    let heap_allocator = crate::runtime_heap_allocator_ptr_or_null();
    let dialog =
        unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(null);
    let dialog_vt = if dialog != null {
        unsafe { safe_read_usize(dialog) }.unwrap_or(null)
    } else {
        null
    };
    let press_start = if dialog_vt
        == er_game_base::mem::game_data_addr(
            base,
            TITLE_TOP_DIALOG_VTABLE_RVA,
            "TITLE_TOP_DIALOG_VTABLE_RVA",
        ) {
        unsafe { title_press_button_component_ready(dialog, base) }
    } else {
        None
    };
    let title_state = if dialog_vt
        == er_game_base::mem::game_data_addr(
            base,
            TITLE_TOP_DIALOG_VTABLE_RVA,
            "TITLE_TOP_DIALOG_VTABLE_RVA",
        ) {
        Some(unsafe { title_dialog_state(dialog, base) })
    } else {
        None
    };
    if committed != TITLE_STEP_MENU_JOB_WAIT
        || requested != TITLE_STEP_MENU_JOB_WAIT
        || table
            != er_game_base::mem::game_data_addr(
                base,
                INNER_TITLE_STATE_TABLE_RVA,
                "INNER_TITLE_STATE_TABLE_RVA",
            )
        || session == null
        || game_data_man == null
        || profile_summary == null
        || iodev == null
        || heap_allocator == null
        || press_start.is_none()
        || title_state.is_none()
    {
        return None;
    }
    let press_start = press_start?;
    let title_state = title_state?;
    Some(ProductCoreAutoloadReady {
        committed,
        requested,
        table,
        session,
        game_data_man,
        profile_summary,
        iodev,
        heap_allocator,
        title_dialog: dialog,
        title_in_loop: title_state.in_loop,
        title_in_textfadeout: title_state.in_textfadeout,
        menu_opened_latch: title_state.menu_opened_latch,
        press_start_proxy: press_start.proxy,
        press_start_context: press_start.context,
    })
}
unsafe fn hide_title_press_start_proxy(base: usize, dialog: usize, proxy: usize, context: usize) {
    if proxy == TITLE_OWNER_SCAN_START_ADDRESS || proxy == 0 {
        return;
    }
    let value = proxy + 0x18;
    TITLE_PRESS_START_GFX_VALUE.store(value, Ordering::SeqCst);
    let set_visible: unsafe extern "system" fn(usize, u8) = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_PRESS_START_SET_VISIBLE_RVA,
                "TITLE_PRESS_START_SET_VISIBLE_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    unsafe { set_visible(proxy, 0) };
    let prev = TITLE_PRESS_START_GFX_HIDE_CALLS.fetch_add(1, Ordering::SeqCst);
    TITLE_PRESS_START_GFX_HIDE_LAST_DIALOG.store(dialog, Ordering::SeqCst);
    TITLE_PRESS_START_GFX_HIDE_LAST_PROXY.store(proxy, Ordering::SeqCst);
    TITLE_PRESS_START_GFX_HIDE_LAST_CONTEXT.store(context, Ordering::SeqCst);
    TITLE_PRESS_START_GFX_HIDE_LAST_CALLER_PHASE
        .store(OWN_STEPPER_PHASE.load(Ordering::SeqCst), Ordering::SeqCst);
    if prev == 0 {
        append_autoload_debug(format_args!(
            "title-cover-part-a: hid 05_000_Title PressStart/StaticSystemText_101000 via SceneObjProxy visibility wrapper 0x{:x} dialog=0x{dialog:x} proxy=0x{proxy:x} context=0x{context:x}",
            er_game_base::mem::game_data_addr(
                base,
                TITLE_PRESS_START_SET_VISIBLE_RVA,
                "TITLE_PRESS_START_SET_VISIBLE_RVA"
            ),
        ));
    }
}

pub unsafe fn maybe_hide_title_press_start(base: usize, ready: &ProductCoreAutoloadReady) {
    // Force-hide the title only while the product cover is in front of it: with PressStart hidden
    // the title cannot be advanced by any accept signal, a black screen with no way out.
    if !er_telemetry_core::counters::title_visual_suppression_active() {
        return;
    }
    unsafe {
        hide_title_press_start_proxy(
            base,
            ready.title_dialog,
            ready.press_start_proxy,
            ready.press_start_context,
        )
    };
}

pub unsafe fn maybe_hide_title_logo_surface(base: usize, ready: &ProductCoreAutoloadReady) {
    // Same missed gate as `maybe_hide_title_press_start` above; see the measurement there.
    if !er_telemetry_core::counters::title_visual_suppression_active() {
        return;
    }
    if ready.title_dialog == TITLE_OWNER_SCAN_START_ADDRESS || ready.title_dialog == 0 {
        return;
    }
    let logo = ready.title_dialog + TITLE_LOGO_BACK_VIEW_PARTS_AA8_OFFSET;
    if unsafe { safe_read_usize(logo) }.is_none() {
        return;
    }
    let set_visible: unsafe extern "system" fn(usize, u8) = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA,
                "TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    unsafe { set_visible(logo, 0) };
    let prev = TITLE_LOGO_GFX_HIDE_CALLS.fetch_add(1, Ordering::SeqCst);
    TITLE_LOGO_GFX_HIDE_LAST_DIALOG.store(ready.title_dialog, Ordering::SeqCst);
    TITLE_LOGO_GFX_HIDE_LAST_LOGO.store(logo, Ordering::SeqCst);
    TITLE_LOGO_GFX_HIDE_LAST_CALLER_PHASE
        .store(OWN_STEPPER_PHASE.load(Ordering::SeqCst), Ordering::SeqCst);
    if prev == 0 {
        append_autoload_debug(format_args!(
            "title-cover-part-a: hid {TITLE_LOGO_BACK_VIEW_PARTS_NAME}/{TITLE_LOGO_RESOURCE_NAME} via native SceneObjProxy visibility wrapper 0x{:x} dialog=0x{:x} logo=0x{logo:x}",
            er_game_base::mem::game_data_addr(
                base,
                TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA,
                "TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA"
            ),
            ready.title_dialog,
        ));
    }
}

pub unsafe fn sample_title_profile_portrait_source(base: usize, slot: i32) -> bool {
    if slot < OWN_STEPPER_SLOT_ZERO {
        return false;
    }
    let slot = slot as usize;
    if slot >= TITLE_PROFILE_SLOT_COUNT {
        return false;
    }
    let renderer_slot = er_game_base::mem::game_data_addr_offset(
        base,
        TITLE_CUSTOM_COVER_PROFILE_RENDERER_TABLE_RVA,
        "TITLE_CUSTOM_COVER_PROFILE_RENDERER_TABLE_RVA",
        slot * core::mem::size_of::<usize>(),
    );
    let renderer =
        unsafe { safe_read_usize(renderer_slot) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    let renderer_vtable = if renderer != TITLE_OWNER_SCAN_START_ADDRESS && renderer != 0 {
        unsafe { safe_read_usize(renderer) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
    } else {
        TITLE_OWNER_SCAN_START_ADDRESS
    };
    let offscreen = if renderer_vtable
        == er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
        ) {
        unsafe {
            safe_read_usize(renderer + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
        }
        .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
    } else {
        TITLE_OWNER_SCAN_START_ADDRESS
    };
    let tex_rescap = if offscreen != TITLE_OWNER_SCAN_START_ADDRESS && offscreen != 0 {
        unsafe {
            safe_read_usize(offscreen + TITLE_CUSTOM_COVER_PROFILE_OFFSCREEN_TEX_RESCAP_OFFSET)
        }
        .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
    } else {
        TITLE_OWNER_SCAN_START_ADDRESS
    };
    let tex_index = if renderer_vtable
        == er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
        ) {
        unsafe { safe_read_usize(renderer + TITLE_CUSTOM_COVER_PROFILE_RENDERER_TEX_INDEX_OFFSET) }
            .map(|value| value & 0xffff_ffff)
            .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
    } else {
        TITLE_OWNER_SCAN_START_ADDRESS
    };
    let ready_754 = if renderer != TITLE_OWNER_SCAN_START_ADDRESS && renderer != 0 {
        unsafe { safe_read_u8(renderer + TITLE_CUSTOM_COVER_PROFILE_RENDER_READY_FIELD_754) }
            .map(usize::from)
            .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
    } else {
        TITLE_OWNER_SCAN_START_ADDRESS
    };
    let ready_755 = if renderer != TITLE_OWNER_SCAN_START_ADDRESS && renderer != 0 {
        unsafe { safe_read_u8(renderer + TITLE_CUSTOM_COVER_PROFILE_RENDER_READY_FIELD_755) }
            .map(usize::from)
            .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
    } else {
        TITLE_OWNER_SCAN_START_ADDRESS
    };
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_SAMPLE_CALLS.fetch_add(1, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_SLOT.store(slot, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_RENDERER.store(renderer, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_RENDERER_VTABLE.store(renderer_vtable, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_OFFSCREEN_REND.store(offscreen, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_TEX_RESCAP.store(tex_rescap, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_TEX_INDEX.store(tex_index, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_READY_754.store(ready_754, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_SOURCE_READY_755.store(ready_755, Ordering::SeqCst);
    renderer_vtable
        == er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
        )
        && offscreen != TITLE_OWNER_SCAN_START_ADDRESS
        && offscreen != 0
        && tex_rescap != TITLE_OWNER_SCAN_START_ADDRESS
        && tex_rescap != 0
        && ready_754 != TITLE_OWNER_SCAN_START_ADDRESS
        && ready_755 != TITLE_OWNER_SCAN_START_ADDRESS
}

pub unsafe fn maybe_refresh_title_profile_cover(base: usize, ready: &ProductCoreAutoloadReady) {
    if ready.profile_summary == TITLE_OWNER_SCAN_START_ADDRESS || ready.profile_summary == 0 {
        return;
    }
    if TITLE_CUSTOM_COVER_PROFILE_RENDER_REFRESH_CALLS
        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let init: unsafe extern "system" fn() = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_CUSTOM_COVER_PROFILE_RENDER_INIT_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDER_INIT_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    let refresh: unsafe extern "system" fn() = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_CUSTOM_COVER_PROFILE_RENDER_REFRESH_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDER_REFRESH_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    unsafe { init() };
    unsafe { sample_title_profile_portrait_source(base, OWN_STEPPER_SLOT_ZERO) };
    unsafe { refresh() };
    TITLE_CUSTOM_COVER_PROFILE_RENDER_REFRESH_LAST_PROFILE_SUMMARY
        .store(ready.profile_summary, Ordering::SeqCst);
    TITLE_CUSTOM_COVER_PROFILE_RENDER_REFRESH_LAST_CALLER_PHASE
        .store(OWN_STEPPER_PHASE.load(Ordering::SeqCst), Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "title-cover-part-b: initialized profile renderer table via 0x{:x}, refreshed post-SL2 profile portrait render targets via 0x{:x} profile_summary=0x{:x} target={TITLE_CUSTOM_COVER_SYSTEX_TARGET} renderer={TITLE_CUSTOM_COVER_PROFILE_RENDERER_CLASS}",
        er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDER_INIT_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDER_INIT_RVA"
        ),
        er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDER_REFRESH_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDER_REFRESH_RVA"
        ),
        ready.profile_summary,
    ));
}

pub unsafe fn product_core_autoload_tick(module_base: usize, slot: i32, tick: u64) -> bool {
    if !product_autoload_enabled() {
        return false;
    }
    PRODUCT_CORE_AUTOLOAD_TICKS.fetch_add(1, Ordering::SeqCst);
    let phase = OWN_STEPPER_PHASE.load(Ordering::SeqCst);
    PRODUCT_CORE_LAST_PHASE.store(phase, Ordering::SeqCst);
    // NOTE: the stats-panel neutral-bg register is not called here -- this product-core tick only runs
    // on the `direct_menu_load` path (product_autoload_armed), whereas the product `save_requested`
    // autoload never enters it. The register lives on the always-running FrameBegin game task in
    // `spawn_recurring_effects_task` (src/lib.rs) so it fires on every autoload path.
    if phase == OWN_STEPPER_PHASE_DONE {
        return true;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // In-world finalize-drive recovery. The tick early-returns at the title_owner gate below, and
    // title_owner() is None in-world, so the rt5d recovery further down never runs for load2's
    // in-world frozen mms18. Resolve MoveMapStep via the cached owner here, before that gate, and
    // drive menuData+0x5d=1 at the exact frozen-finalize signature so load2 walks 18->19->20 the same
    // non-warp way load1 does (load1: rt5d/end5e=1, warp=0, run 1042). Gated on active-switch +
    // requestCode==1 + mms_state(+0x48)==18 + finalize(+0x12a)==0 + cVar10 inputs (0x5d/0x5e)==0
    // after a sustained streak, so a healthy load never trips it; clears 0x5d the frame mms leaves
    // 18 (avoids the ~4s bounce).
    {
        let active_switch = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED;
        let mut cowner = TITLE_OWNER_PTR.load(Ordering::SeqCst);
        if cowner == null {
            cowner = TITLE_SETSTATE_TRACE_LAST_OWNER.load(Ordering::SeqCst);
        }
        let cingame = if cowner != null {
            unsafe { safe_read_usize(cowner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) }
                .filter(|&v| v > 0x10000)
        } else {
            None
        };
        let creq = cingame
            .and_then(|ig| unsafe { safe_read_i32(ig + IN_GAME_STEP_REQUEST_CODE_D8_OFFSET) })
            .unwrap_or(-1);
        // Prefer write_oracle's MoveMapStep pointer: the cached-owner walk reads a stale step for load2
        // (13-16, not the true 18). Fall back to the local walk only if the oracle has not published
        // a pointer yet this session.
        let reliable_mms = ORACLE_RELIABLE_MMS_PTR.load(Ordering::SeqCst);
        let cmms = if reliable_mms > 0x10000 {
            Some(reliable_mms)
        } else {
            cingame
                .and_then(|ig| unsafe { safe_read_usize(ig + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) })
                .filter(|&v| v > 0x10000)
        };
        let cstate = cmms
            .and_then(|m| unsafe { safe_read_i32(m + INGAMESTEP_STEP_STATE_OFFSET) })
            .unwrap_or(-1);
        let cfin = cmms
            .and_then(|m| unsafe { safe_read_u8(m + MOVEMAPSTEP_FINALIZE_SUBSTATE_12A_OFFSET) })
            .unwrap_or(0xff);
        let cmenu = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                module_base,
                CS_MENU_MAN_GLOBAL_RVA,
                "CS_MENU_MAN_GLOBAL_RVA",
            ))
        }
        .filter(|&m| m > 0x10000)
        .and_then(|m| unsafe { safe_read_usize(m + CS_MENU_MAN_MENU_DATA_OFFSET) })
        .filter(|&d| d > 0x10000);
        let c5d = cmenu
            .and_then(|d| unsafe { safe_read_u8(d + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) })
            .unwrap_or(0xff);
        let c5e = cmenu
            .and_then(|d| unsafe { safe_read_u8(d + CS_MENU_DATA_ENDING_FLAG_5E_OFFSET) })
            .unwrap_or(0xff);
        // Gate on the reliable mms_state/finalize (creq dropped from the gate -- it comes from the
        // possibly-stale cached-owner ingame; kept in the log only). mms_state==18 && finalize==0 with
        // cVar10 inputs (0x5d/0x5e) both 0 is load2's exact frozen-finalize signature.
        // Forcing the finalize on the incoming load diverges from vanilla, so it is scoped to the
        // outgoing switch window (phase RETURN_TITLE_REQUESTED..AUTOLOAD_HANDOFF, exclusive): there the
        // outgoing world is still the live InGameStep, and driving menuData+0x5d=1 walks its MoveMapStep
        // 18->Cleanup(19)->Finish(20)->_Common_Finalize, releasing the pre-quit world's render globals
        // before own_load rebuilds fresh. It never fires on the boot autoload (phase idle). Opt-in via
        // er-quickload-enable-outgoing-teardown.txt (default off).
        let finalize_forcing_enabled = crate::compat::gating::outgoing_teardown_enabled()
            && active_switch
            && SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
                < SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF;
        let frozen_mms18 = finalize_forcing_enabled
            && cstate == MOVEMAPSTEP_STEP_MOVEMAP_INDEX
            && cfin == 0
            && c5d == 0
            && c5e == 0;
        if frozen_mms18 {
            if let Some(d) = cmenu {
                // Fire after ~2s of a held frozen signature (40 frames; load2 froze 26s in prior runs,
                // and a healthy load leaves 18 / walks cfin within a few frames, so this can't trip on a
                // transient). Short so the RAM-gated drive completes before an incidental unfocused-mouse
                // click can contaminate the run (the game accepts unfocused mouse input).
                let streak = INWORLD_FINALIZE_DRIVE_STREAK.fetch_add(1, Ordering::SeqCst) + 1;
                if streak >= INWORLD_FINALIZE_DRIVE_RELEASE_FRAMES
                    && INWORLD_FINALIZE_DRIVE_SET
                        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    unsafe {
                        *((d + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) as *mut u8) = 1;
                    }
                    let n = INWORLD_FINALIZE_DRIVE_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                    append_autoload_debug(format_args!(
                        "IN-WORLD FINALIZE DRIVE #{n}: drove menuData+0x5d=1 at frozen in-world mms18 (streak={streak} creq={creq} cstate={cstate} cfin={cfin} c5d=0 c5e=0) -- cached-owner path past the title_owner gate; non-warp finalize driver (load1 path)"
                    ));
                }
            }
        } else {
            // Why-NOT: load2 at mms18 but the frozen signature was not met -> name which field blocks so
            // a run is conclusive even if the drive never fires (throttled). Only at cstate==18.
            if cstate == MOVEMAPSTEP_STEP_MOVEMAP_INDEX {
                let w = INWORLD_FINALIZE_DRIVE_WHYNOT_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                if w <= 20 || w.is_multiple_of(20) {
                    append_autoload_debug(format_args!(
                        "IN-WORLD FINALIZE DRIVE WHY-NOT #{w}: frozen_mms18=false at cstate=18 -- active_switch={active_switch}(phase={}) creq={creq} cfin={cfin} c5d={c5d} c5e={c5e} cmenu={} (needs active_switch && creq==1 && cfin==0 && c5d==0 && c5e==0)",
                        SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst),
                        cmenu.is_some()
                    ));
                }
            }
            INWORLD_FINALIZE_DRIVE_STREAK.store(0, Ordering::SeqCst);
            if INWORLD_FINALIZE_DRIVE_SET.load(Ordering::SeqCst) == 1
                && cstate != MOVEMAPSTEP_STEP_MOVEMAP_INDEX
            {
                INWORLD_FINALIZE_DRIVE_SET.store(0, Ordering::SeqCst);
                if let Some(d) = cmenu {
                    unsafe {
                        *((d + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) as *mut u8) = 0;
                    }
                }
                let n = INWORLD_FINALIZE_DRIVE_COUNT.load(Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "IN-WORLD FINALIZE DRIVE: mms left step 18 (cstate={cstate}) after {n} drive(s); cleared menuData+0x5d"
                ));
            }
        }
    }
    let Some(owner_ptr) = (unsafe { title_owner(module_base) }) else {
        PRODUCT_CORE_READY_BLOCKS.fetch_add(1, Ordering::SeqCst);
        PRODUCT_CORE_LAST_BLOCKER.store(PRODUCT_CORE_BLOCKER_NO_TITLE_OWNER, Ordering::SeqCst);
        if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
            append_autoload_debug(format_args!(
                "product-core-autoload: waiting for title owner before native save-load core tick={tick}"
            ));
        }
        return true;
    };
    let owner = owner_ptr as usize;
    if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
    {
        SYSTEM_QUIT_QUICKLOAD_LAST_TITLE_OWNER.store(owner, Ordering::SeqCst);
        if SYSTEM_QUIT_QUICKLOAD_PHASE
            .compare_exchange(
                SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED,
                SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
        {
            SYSTEM_QUIT_QUICKLOAD_TITLE_OWNER_SEEN_COUNT.fetch_add(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "system-quit-quickload: title owner appeared after internal return-title request owner=0x{owner:x}; handing off to product Continue autoload"
            ));
        }
        // NOTE: the return-title chain submit is intentionally not done here. This product-core
        // tick runs on the game task, concurrently with the game's menu/Scaleform pump; submitting
        // the return-title job from here races that pump and corrupts Scaleform state (observed:
        // non-deterministic execute-fault into Scaleform string data). The submit is done in
        // menu-pump ownership from the MenuWindowJob::Run hook instead.
    }
    PRODUCT_CORE_OWNER_TICKS.fetch_add(1, Ordering::SeqCst);
    PRODUCT_CORE_LAST_OWNER.store(owner, Ordering::SeqCst);
    // TITLE_STEP_END_FLOW (7) / TITLE_STEP_END_FLOW_WAIT (8) are the enum-backed teardown-state
    // constants (constants::stats_panel_background); the parent-fix below forces them to GameStepWait(6).
    if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        == SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
        && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst) > 0
    {
        let committed =
            unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }.unwrap_or(-1);
        let requested = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_OFFSET) }.unwrap_or(-1);
        if matches!(committed, TITLE_STEP_END_FLOW | TITLE_STEP_END_FLOW_WAIT)
            || matches!(requested, TITLE_STEP_END_FLOW | TITLE_STEP_END_FLOW_WAIT)
        {
            unsafe {
                *((owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) as *mut i32) =
                    TITLE_STEP_GAME_STEP_WAIT;
                *((owner + TITLE_OWNER_STATE_OFFSET) as *mut i32) = TITLE_STEP_GAME_STEP_WAIT;
            }
            append_autoload_debug(format_args!(
                "AUTOLOAD-HANDOFF PRODUCT-CORE PARENT FIX: TitleStep {committed}/{requested} -> GameStepWait(6) for reload epoch {}; prevents EndFlow/EndFlowWait returning the loaded world to title",
                SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst)
            ));
        }
    }
    let gm = game_man_ptr_or_null();
    let mut return_title_job_predicate_bc4 = if gm != null {
        unsafe { safe_read_usize(gm + GAME_MAN_RETURN_TITLE_JOB_PREDICATE_BC4_OFFSET) }
            .map(|v| v as u32 as usize)
            .unwrap_or(usize::MAX)
    } else {
        usize::MAX
    };
    PRODUCT_CORE_LAST_RETURN_TITLE_JOB_PREDICATE_BC4
        .store(return_title_job_predicate_bc4, Ordering::SeqCst);
    // Switch-outcome oracle (read-only). Runs whenever a slot is picked,
    // outside the dormancy gate below, so it observes the post-commit native session too. CSMenuMan comes
    // from CS_MENU_MAN_GLOBAL_RVA (2.7.2.0 +0x3d72840), build-checked like every other read
    // of it here; literals: in-game menu job +0x798, InGameStep = TitleStep(owner)+0x2e8, requestCode +0xd8.
    // The trace classifies the outcome with no eyeballs: stable_frames (player present + requestCode==2 +
    // menu_job!=0) climbing high = LOADED_STABLE; resetting after a peak = the world dropped (bounce/reload);
    // the line stopping = froze; bc4 stuck at 1 = never-tears-down freeze.
    if slot >= OWN_STEPPER_SLOT_ZERO && gm != null {
        let player_present = unsafe { PlayerIns::local_player_mut() }.is_ok();
        let ig_d8 = if owner != null {
            unsafe { safe_read_usize(owner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) }
                .filter(|&ig| ig > 0x10000)
                .and_then(|ig| unsafe { safe_read_i32(ig + IN_GAME_STEP_REQUEST_CODE_D8_OFFSET) })
                .unwrap_or(-1)
        } else {
            -1
        };
        let menu_man = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                module_base,
                CS_MENU_MAN_GLOBAL_RVA,
                "CS_MENU_MAN_GLOBAL_RVA",
            ))
        }
        .filter(|&m| m > 0x10000);
        let menu_job = menu_man
            .and_then(|m| unsafe { safe_read_usize(m + 0x798) })
            .unwrap_or(0);
        let loading_screen_field10 = menu_man
            .and_then(|m| unsafe { safe_read_u8(m + 0x730) })
            .map(|v| v as i32)
            .unwrap_or(-1);
        let loading_screen_field11 = menu_man
            .and_then(|m| unsafe { safe_read_u8(m + 0x731) })
            .map(|v| v as i32)
            .unwrap_or(-1);
        // MoveMapStep child state (3rd-load root, 2026-07-16 Ghidra). InGameStep step 7
        // STEP_MoveMap_Update loops until the MoveMapStep child's own step machine finishes (gate
        // 0x140eb8a90, 1.16.1 dump FUN_140eb5550); only then does requestCode(ig_d8) go 1->2. On the softlock the child is
        // created (step 6 STEP_MoveMap_Init ran) but never finishes, so ig_d8 stays 1 and step 7
        // self-loops. Read the child's internal step + world-res streaming state so the stuck point
        // is a RAM semaphore. All reads are
        // safe_read (null/garbage -> None) on the game-thread tick; identical chain to submit.rs.
        let ig_ptr = if owner != null {
            unsafe { safe_read_usize(owner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) }
                .filter(|&v| v > 0x10000)
        } else {
            None
        };
        let mms = ig_ptr
            .and_then(|ig| unsafe { safe_read_usize(ig + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) })
            .filter(|&v| v > 0x10000);
        // The world-res loadlist is built by STEP_MoveMap_LoadlistInit only when
        // worldloadlistlistVirtualPath.size (InGameStep+0x220) != 0, storing the cap at +0x238. At the
        // step-3 stall, ll_size==0 + ll_fcap==0 == "loadlist never built for the target area".
        let ll_size = ig_ptr
            .and_then(|ig| unsafe {
                safe_read_usize(ig + INGAMESTEP_WORLDLOADLIST_VPATH_SIZE_220_OFFSET)
            })
            .unwrap_or(usize::MAX);
        let ll_fcap = ig_ptr
            .and_then(|ig| unsafe {
                safe_read_usize(ig + INGAMESTEP_LOADLISTLIST_FILECAP_238_OFFSET)
            })
            .unwrap_or(0);
        // The loadlist virtual path CONTENT: is it the target map (m28) or a stale map (m60)? DLString
        // wchar; size 35 > 7 so it is heap (data = *(base+0x210)). Read the ASCII low byte of each wchar
        // (map paths are ASCII) into a string -- reveals the map id in the path (e.g. .../m28.. vs /m60..).
        let ll_path = if ll_size > 0 && ll_size < 200 {
            ig_ptr
                .and_then(|ig| unsafe {
                    safe_read_usize(ig + INGAMESTEP_WORLDLOADLIST_VPATH_BASE_210_OFFSET)
                })
                .filter(|&v| v > 0x10000)
                .map(|heap| {
                    let mut s = String::new();
                    for i in 0..ll_size.min(72) {
                        let b = unsafe { safe_read_u8(heap + i * 2) }.unwrap_or(0);
                        if b == 0 {
                            break;
                        }
                        s.push(if (0x20..0x7f).contains(&b) {
                            b as char
                        } else {
                            '?'
                        });
                    }
                    s
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        let mms_step = mms
            .and_then(|m| unsafe { safe_read_i32(m + INGAMESTEP_STEP_STATE_OFFSET) })
            .unwrap_or(-1);
        let mms_wrm = mms
            .and_then(|m| unsafe { safe_read_usize(m + MOVEMAPSTEP_WORLDRES_F0_OFFSET) })
            .filter(|&v| v > 0x10000);
        let mms_resmgr = mms_wrm
            .and_then(|w| unsafe { safe_read_usize(w + WORLDRES_RESMGR_10_OFFSET) })
            .filter(|&v| v > 0x10000);
        // DEST-block register (RE wf_3f1e7d9a): worldres+0xb798 = current dest BlockId the WorldResWait
        // drives to, +0xb79c = previous. ResetAreaResLists sets b798=-1 each load; 1.16.1 dump
        // FUN_14066da30 pushes
        // the target on a "changed" transition. If on the reload b798 stays -1/stale (not 0x1c000000)
        // while it is 0x1c000000 on the first load, the dest was never seeded -> area never activates
        // -> world RES wait. Read-only.
        let (mms_b798, mms_b79c) = if let Some(wio) = mms_resmgr {
            (
                unsafe { safe_read_i32(wio + 0xb798) }.unwrap_or(-2),
                unsafe { safe_read_i32(wio + 0xb79c) }.unwrap_or(-2),
            )
        } else {
            (-2, -2)
        };
        let mms_b7c1 = mms_resmgr
            .and_then(|r| unsafe { safe_read_u8(r + RESMGR_STREAM_ENABLE_B7C1_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        let mms_blocks = mms_resmgr
            .and_then(|r| unsafe { safe_read_i32(r + RESMGR_BLOCK_COUNT_B3140_OFFSET) })
            .unwrap_or(-1);
        // Step-3 (world RES wait) determinant: the BlockId step 3 waits on (FieldArea+0x2c) and whether
        // its areaId is present in the world's loaded-block list. `mms_wrm` = FieldArea, `mms_resmgr` =
        // worldInfoOwner. Only scan the list at step 3 (bounded cost). `mms_cur_block` = the target
        // BlockId; `mms_block_found` = is that block's areaId among the loaded blocks (1 yes / 0 no /
        // -1 not scanned); `mms_block_areas` = the loaded blocks' areaIds (first few) for comparison.
        // The BlockId areaId is one byte of the u32; we match against every byte to stay byte-order-safe.
        let mms_cur_block = mms_wrm
            .and_then(|fa| unsafe { safe_read_i32(fa + FIELDAREA_CURRENT_BLOCK_ID_2C_OFFSET) })
            .map(|v| v as u32)
            .unwrap_or(u32::MAX);
        let (
            mms_block_found,
            mms_block_areas,
            mms_blk_2c,
            mms_blk_2d,
            mms_blk_35,
            mms_blk_ls,
            mms_blk_vt,
            mms_ar_wanted,
            mms_ar_state,
            mms_ar_bres,
            mms_ar_ptr,
            mms_blk_phase2,
        ) = if (MOVEMAPSTEP_STEP_WORLDRESWAIT_INDEX..=8).contains(&mms_step)
            && mms_cur_block != u32::MAX
            && mms_blocks > 0
            && mms_blocks < 256
        {
            let wio = mms_resmgr.unwrap_or(null);
            // areaId is BlockId byte[3] (disasm of 1.16.1 dump FUN_14066d4d0, 1.16.2 0x14066d3e0:
            // `MOVZX R11D, byte ptr [RDX + 0x3]`,
            // then `CMP dword ptr [inner + 0xc], R11D`). So the block the step waits on is the one whose
            // inner+0xc == (curblk >> 24) & 0xff. Match exactly that; matching any byte false-positives
            // on the 0x00 bytes of curblk.
            let cur_area = (mms_cur_block >> 24) & 0xff;
            let mut found = false;
            // The matched block's load-state: the getter return `ls_ptr` (0 = NULL load-state, i.e. the
            // block's load was never kicked off = FUN_14066d4d0's `if(loadstate==0) return 0` bail), and
            // when non-null its bytes +0x2c (load-request flag, set by 1.16.1 dump FUN_14066d8d0), +0x2d
            // (ready), and
            // +0x35 (stream phase; == 10 means loaded). -1 = not read.
            let mut ls_ptr: usize = 0;
            let mut ls_vt: usize = 0;
            let mut ls_2c: i32 = -1;
            let mut ls_2d: i32 = -1;
            let mut ls_35: i32 = -1;
            // Rendered once at the end rather than threaded out as seven more tuple slots.
            let mut ls_phase2 = String::new();
            let mut areas = String::new();
            // WorldAreaRes activation state (RE wf_3f1e7d9a): the matched +0xb3030 entry is the area's
            // WorldAreaRes. +0x1a = "area wanted" flag, +0x1c = activation state machine (0..7; ==6 is
            // the state that permits the block load to start), +0xcd8 = the area's WorldBlockRes count.
            // If on the reload the area's state never reaches 6 (not wanted), the block load never kicks.
            let mut ar_wanted: i32 = -1;
            let mut ar_state: i32 = -1;
            let mut ar_bres: i32 = -1;
            let mut ar_ptr: usize = 0;
            for i in 0..(mms_blocks as usize) {
                let Some(bp) =
                    (unsafe { safe_read_usize(wio + WORLDINFO_BLOCK_LIST_B3030_OFFSET + i * 8) })
                        .filter(|&v| v > 0x10000)
                else {
                    continue;
                };
                let Some(inner) =
                    (unsafe { safe_read_usize(bp + WORLDINFO_BLOCK_ENTRY_INNER_8_OFFSET) })
                        .filter(|&v| v > 0x10000)
                else {
                    continue;
                };
                let area = unsafe { safe_read_i32(inner + WORLDINFO_BLOCK_AREA_ID_C_OFFSET) }
                    .map(|v| v as u32)
                    .unwrap_or(u32::MAX);
                if area == cur_area && !found {
                    found = true;
                    // The matched entry `bp` is area cur_area's WorldAreaRes: read its activation state.
                    ar_wanted = unsafe { safe_read_u8(bp + 0x1a) }
                        .map(|v| v as i32)
                        .unwrap_or(-1);
                    ar_state = unsafe { safe_read_i32(bp + 0x1c) }.unwrap_or(-1);
                    ar_bres = unsafe { safe_read_i32(bp + 0xcd8) }.unwrap_or(-1);
                    ar_ptr = bp;
                    // Stale +0xce0 dump (run-validated root probe 2026-07-17): the getter
                    // (0x140630770; 1.16.2 deobf 0x14062f470) searches WorldAreaRes+0xce0[i] (stride 0xb98), reads
                    // *(entry+0x8)=worldBlockInfo, +0x34=mapId2, matching the requested BlockId
                    // (0x1c000000). ar_bres=1 yet the getter returns null => the resident entry's
                    // mapId2 != 0x1c000000, i.e. a stale block-res left over from the prior in-world
                    // load and never reset on the switch. Dump each entry's mapId2 to identify the
                    // stale block. Change-detected (base ^ first ^ count) so a steady stall logs once.
                    if ar_bres > 0
                        && ar_bres <= 64
                        && let Some(ce0_base) =
                            unsafe { safe_read_usize(bp + 0xce0) }.filter(|&v| v > 0x10000)
                    {
                        let mut mapids = String::new();
                        let mut first: u32 = u32::MAX;
                        for k in 0..ar_bres {
                            let entry = ce0_base + (k as usize) * 0xb98;
                            let wbi = unsafe { safe_read_usize(entry + 0x8) }.unwrap_or(0);
                            let m = if wbi > 0x10000 {
                                unsafe { safe_read_i32(wbi + 0x34) }
                                    .map(|v| v as u32)
                                    .unwrap_or(u32::MAX)
                            } else {
                                u32::MAX
                            };
                            if k == 0 {
                                first = m;
                            }
                            let _ =
                                core::fmt::Write::write_fmt(&mut mapids, format_args!("{m:#x},"));
                        }
                        static LAST_CE0_SIG: core::sync::atomic::AtomicUsize =
                            core::sync::atomic::AtomicUsize::new(0);
                        let sig = ce0_base ^ ((first as usize) << 8) ^ (ar_bres as usize);
                        if LAST_CE0_SIG.swap(sig, core::sync::atomic::Ordering::SeqCst) != sig {
                            append_autoload_debug(format_args!(
                                "STALE-CE0 dump: area=0x{cur_area:x} bp=0x{bp:x} ce0_base=0x{ce0_base:x} cnt={ar_bres} entry_mapids=[{mapids}] -- getter wants 0x{cur_area:x}000000 (blk_ls null => none match)"
                            ));
                        }
                    }
                    // Read the load-state exactly like the game's check (1.16.1 dump FUN_14066d4d0):
                    // block->vtable[0x10](block) returns
                    // the load-state object; then +0x2d / +0x35. This is the same getter the game polls
                    // on this same block every frame, so it is safe. RCX = block (Windows x64 ABI).
                    if let Some(vt) = unsafe { safe_read_usize(bp) }.filter(|&v| v > 0x10000) {
                        ls_vt = vt;
                        if let Some(getter) =
                            unsafe { safe_read_usize(vt + BLOCK_LOADSTATE_GETTER_VT_10_OFFSET) }
                                .filter(|&v| v > 0x10000)
                        {
                            // Two-arg call, matching the game's check (1.16.1 dump FUN_14066d4d0, 1.16.2
                            // deobf 0x14066d3e0): vtable[0x10](rcx=WorldAreaRes, rdx=&blockId) returns the
                            // load-state for that block (a 1-arg call passes garbage in rdx and returns
                            // null). blockId = area<<24 (0x1c000000
                            // for the legacy angrE block, byte[3]==area as the check reads *(blockId+3)).
                            let get_ls: unsafe extern "system" fn(usize, *const u32) -> usize =
                                unsafe { core::mem::transmute(getter) };
                            let block_id: u32 = (cur_area as u32) << 24;
                            let ls = unsafe { get_ls(bp, &block_id as *const u32) };
                            ls_ptr = ls;
                            if ls > 0x10000 {
                                ls_2c =
                                    unsafe { safe_read_u8(ls + BLOCK_LOADSTATE_REQUEST_2C_OFFSET) }
                                        .map(|v| v as i32)
                                        .unwrap_or(-1);
                                ls_2d =
                                    unsafe { safe_read_u8(ls + BLOCK_LOADSTATE_FLAG_2D_OFFSET) }
                                        .map(|v| v as i32)
                                        .unwrap_or(-1);
                                ls_35 =
                                    unsafe { safe_read_u8(ls + BLOCK_LOADSTATE_PHASE_35_OFFSET) }
                                        .map(|v| v as i32)
                                        .unwrap_or(-1);
                                // Phase-2 stall discriminators. `fc_*` above scans the caps on the
                                // WorldAreaRes and reported all-loaded while this block sat at phase
                                // 2, so the caps phase 2 actually waits on may be the block's own.
                                // Sample both those and the `[+0x2f]` gate that decides whether phase
                                // 2 polls at all. Read-only; no call, no write.
                                let ls_2f = unsafe {
                                    safe_read_u8(ls + BLOCK_LOADSTATE_ASSET_GATE_2F_OFFSET)
                                }
                                .map(|v| v as i32)
                                .unwrap_or(-1);
                                let ls_3c = unsafe {
                                    safe_read_u8(ls + BLOCK_LOADSTATE_COUNTDOWN_3C_OFFSET)
                                }
                                .map(|v| v as i32)
                                .unwrap_or(-1);
                                let ls_06 =
                                    unsafe { safe_read_u8(ls + BLOCK_LOADSTATE_GAVEUP_06_OFFSET) }
                                        .map(|v| v as i32)
                                        .unwrap_or(-1);
                                let mut caps = String::new();
                                for slot in BLOCK_LOADSTATE_FILECAP_SLOTS {
                                    let Some(cap) = (unsafe { safe_read_usize(ls + slot) })
                                        .filter(|&v| v > 0x10000)
                                    else {
                                        let _ = core::fmt::Write::write_fmt(
                                            &mut caps,
                                            format_args!("+{slot:x}:none,"),
                                        );
                                        continue;
                                    };
                                    let st =
                                        unsafe { safe_read_u8(cap + FD4_FILECAP_STATUS_88_OFFSET) }
                                            .map(|v| v as i32)
                                            .unwrap_or(-1);
                                    let bytes = unsafe {
                                        safe_read_usize(cap + FD4_FILECAP_BYTES_90_OFFSET)
                                    }
                                    .unwrap_or(0);
                                    // Why `msbResCap == 0` -- the two surviving explanations.
                                    // `bytes` is `MsbFileCap::msbResCap`, written at exactly one
                                    // site, guarded on the cap's content being non-null (see the
                                    // constant's docs). So a null here means the parse never ran,
                                    // and the question is whether this cap is (a) fresh, built by
                                    // this reload, whose file read came back empty, or (b) a
                                    // cache-hit survivor from the previous load that was never
                                    // reparsed. `rc`/`fl` separate those; `ct` shows whether the
                                    // content the callback gates on is present right now.
                                    let rc = unsafe {
                                        safe_read_usize(cap + FD4_FILECAP_REFCOUNT_58_OFFSET)
                                    }
                                    .map(|v| (v & 0xffff_ffff) as i64)
                                    .unwrap_or(-1);
                                    let fl =
                                        unsafe { safe_read_u8(cap + FD4_FILECAP_FLAGS_89_OFFSET) }
                                            .map(|v| v as i32)
                                            .unwrap_or(-1);
                                    let lp = unsafe {
                                        safe_read_usize(cap + FD4_FILECAP_LOADPROCESS_78_OFFSET)
                                    }
                                    .unwrap_or(0);
                                    let (proc_ptr, content, csize, acq) =
                                        unsafe { fd4_filecap_content_state(lp) };
                                    let name = unsafe { fd4_filecap_name(cap) };
                                    let _ = core::fmt::Write::write_fmt(
                                        &mut caps,
                                        format_args!(
                                            "+{slot:x}:st={st}/bytes={bytes:#x}/rc={rc}/fl={fl:#x}\
                                             /lp={lp:#x}/proc={proc_ptr:#x}/ct={content:#x}\
                                             /csz={csize:#x}/acq={acq}/name='{name}',"
                                        ),
                                    );
                                }
                                // At the softlock the native loading screen holds the screen, where a
                                // healthy load only flashes it for about a vblank: sample both
                                // loading-screen surfaces at the stall.
                                let module_base = game_module_base().ok().filter(|&b| b != 0);
                                let (now_loading, fake_cover) = match module_base {
                                    Some(b) => (unsafe { now_loading_active(b) } as i32, unsafe {
                                        fake_loading_screen_visible(b)
                                    }
                                        as i32),
                                    None => (-1, -1),
                                };
                                // The caps above name `mapstudio_dlc2:/m28_*.msb`, so dump the DLIO
                                // alias that prefix resolves through. An alias present but empty is
                                // a 0-byte read by construction, which is the null `msbResCap`.
                                let roots = match module_base {
                                    Some(b) => unsafe { dlio_virtual_roots_summary(b) },
                                    None => String::from("<nobase>"),
                                };
                                let _ = core::fmt::Write::write_fmt(
                                    &mut ls_phase2,
                                    format_args!(
                                        " blk_2f={ls_2f} blk_3c={ls_3c} blk_06={ls_06}\
                                         blk_nowloading={now_loading} blk_fakecover={fake_cover}\
                                         blk_roots=[{roots}] blk_caps=[{caps}]"
                                    ),
                                );
                            }
                        }
                    }
                }
                if i < 40 {
                    let _ = core::fmt::Write::write_fmt(&mut areas, format_args!("{area:#x},"));
                }
            }
            (
                if found { 1 } else { 0 },
                areas,
                ls_2c,
                ls_2d,
                ls_35,
                ls_ptr,
                ls_vt,
                ar_wanted,
                ar_state,
                ar_bres,
                ar_ptr,
                ls_phase2,
            )
        } else {
            (
                -1,
                String::new(),
                -1,
                -1,
                -1,
                0,
                0,
                -1,
                -1,
                -1,
                0,
                String::new(),
            )
        };
        // File-cap readiness (RE of 1.16.1 dump FUN_140613710): the state-2 handler advances 2->3 only when every present
        // FD4FileCap slot on the WorldAreaRes has load-status +0x88 == 0x04. Scan them so the stall shows
        // whether a file cap is stuck (present but not 0x04) -- vs all-loaded (=> the CSEmkResMan gate is
        // what stalls). Read-only, bounded.
        let (mms_fc_present, mms_fc_notloaded, mms_fc_stuck) = {
            const GROUPS: &[(usize, usize)] = &[
                (0x28, 5),
                (0x50, 5),
                (0x78, 1),
                (0x80, 1),
                (0x88, 7),
                (0xc0, 1),
                (0xc8, 1),
                (0xd0, 1),
                (0x470, 1),
                (0x480, 1),
            ];
            if mms_ar_ptr > 0x10000 {
                let mut present = 0i32;
                let mut notloaded = 0i32;
                let mut stuck = String::new();
                for &(base, cnt) in GROUPS {
                    for i in 0..cnt {
                        let slot = base + i * 8;
                        let Some(cap) = (unsafe { safe_read_usize(mms_ar_ptr + slot) })
                            .filter(|&v| v > 0x10000)
                        else {
                            continue;
                        };
                        present += 1;
                        let st = unsafe { safe_read_u8(cap + 0x88) }.unwrap_or(0xff);
                        if st != 0x04 {
                            notloaded += 1;
                            if stuck.len() < 80 {
                                let _ = core::fmt::Write::write_fmt(
                                    &mut stuck,
                                    format_args!("+{slot:x}:{st:#x},"),
                                );
                            }
                        }
                    }
                }
                (present, notloaded, stuck)
            } else {
                (-1, -1, String::new())
            }
        };
        // Overworld-residual check: the overworld block list (+0xb3148, count +0xb31d0). If the boot
        // char's m60 overworld blocks (area 0x3c) are still resident here while step 3 waits on the
        // incoming legacy block (area 0x1c), the overworld residual is starving the legacy load-request.
        let (mms_ow_count, mms_ow_areas) = if (MOVEMAPSTEP_STEP_WORLDRESWAIT_INDEX..=8)
            .contains(&mms_step)
            && mms_resmgr.is_some()
        {
            let wio = mms_resmgr.unwrap_or(null);
            let cnt = unsafe { safe_read_i32(wio + WORLDINFO_OVERWORLD_COUNT_B31D0_OFFSET) }
                .unwrap_or(-1);
            let mut s = String::new();
            if cnt > 0 && cnt < 256 {
                for i in 0..(cnt as usize).min(24) {
                    let bid = unsafe {
                        safe_read_i32(wio + WORLDINFO_OVERWORLD_LIST_B3148_OFFSET + i * 4)
                    }
                    .map(|v| v as u32)
                    .unwrap_or(u32::MAX);
                    let a = (bid >> 24) & 0xff;
                    let _ = core::fmt::Write::write_fmt(&mut s, format_args!("{a:#x},"));
                }
            }
            (cnt, s)
        } else {
            (-1, String::new())
        };
        // Step-3 null block-res detector. When a switch reaches world RES wait (step 3) with the
        // incoming block's load-state null (blk_ls=0), the block-res entry was never created. The stall
        // persists across steps 3 and 4 (both wait on the same block-res), so the streak counts across
        // steps 3..=8, on the null load-state alone (curblk flickers to 0xffffffff while the world-res
        // is half set up). Gated on IN_WORLD_REACHED==yes so only a switch reload counts, never the
        // sub-second boot-load transient; that is what allows a 30-frame threshold.
        if IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES
            && (MOVEMAPSTEP_STEP_WORLDRESWAIT_INDEX..=8).contains(&mms_step)
            && mms_blk_ls == 0
        {
            SWITCH_WORLDRES_NULL_STREAK.fetch_add(1, Ordering::SeqCst);
        } else {
            SWITCH_WORLDRES_NULL_STREAK.store(0, Ordering::SeqCst);
        }
        if SWITCH_WORLDRES_NULL_STREAK.load(Ordering::SeqCst) >= 8
            && ((mms_cur_block >> 24) & 0xff) != 0
            && mms_resmgr.unwrap_or(0) >= 0x10000
            && ll_fcap >= 0x10000
            && SWITCH_WORLDRES_REBUILD_TRIED.swap(1, Ordering::SeqCst) == 0
        {
            let owner = mms_resmgr.unwrap_or(0);
            SWITCH_WORLDRES_REBUILD_COUNT.fetch_add(1, Ordering::SeqCst);
            // Detect-only. Calling CS::WorldInfoOwner::ProcessMsbLoadLists here (step 3-4) faults
            // (2026-07-17): its ResetAreaResLists + PopulateLists is only safe at STEP_MoveMap_Init
            // (0x140aed8f0; 1.16.2 0x140aec120; _Common_Initialize 0x140aeeff0, 1.16.2 0x140aed820),
            // before the world streams. The cause was the block id: `STEP_MoveMap_Init` takes
            // MoveMapStep+0xdc from `GameMan::GetMoveMapStepBlockId()` = GameMan+0x14 and clears it, and
            // the switch path left it 0xffffffff. `seed_move_map_step_block_id` in
            // own_load/loaders/switch_reload.rs sets it from the mounted c30 before continue_confirm.
            if let Ok(addr) = game_rva(WORLDINFO_PROCESS_MSB_LOADLISTS_RVA) {
                let _ = addr;
                let _ = owner;
                append_autoload_debug(format_args!(
                    "STEP-3 STALL DETECTED (reactive ProcessMsbLoadLists disabled -- it AVs mid-stream): owner=0x{owner:x} fcap=0x{ll_fcap:x} area=0x{:x} curblk=0x{:x} streak={} -- fix belongs at STEP_MoveMap_Init, not here",
                    (mms_cur_block >> 24) & 0xff,
                    mms_cur_block,
                    SWITCH_WORLDRES_NULL_STREAK.load(Ordering::SeqCst)
                ));
            }
        }
        // STEP_MoveMap advance gate (MoveMapStep+0x4b8 low / +0x4b9 high). lo=1 -> ready to advance;
        // lo=0 -> blocked; lo=0,hi=1 -> WorldChrMan-not-ready (0x100). Blocked-with-bc4=1 is the softlock.
        let mms_gate_lo = mms
            .and_then(|m| unsafe { safe_read_u8(m + MOVEMAPSTEP_ADVANCE_GATE_LO_4B8_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        let mms_gate_hi = mms
            .and_then(|m| unsafe { safe_read_u8(m + MOVEMAPSTEP_ADVANCE_GATE_HI_4B9_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        // STEP_MoveMap 18->19 transition state (bc4 was blocker #1; this pins blocker #2). next=next step
        // (18 = STEP_MoveMap not requesting advance; 19 = requested but pump not committing). done50 = the
        // FD4 "step complete" flag (must go 1 to advance). hold270 = fade hold-timer bits (frozen nonzero =
        // fade stuck opaque). cd100/req248 = finalize counters.
        let mms_next = mms
            .and_then(|m| unsafe { safe_read_i32(m + MOVEMAPSTEP_NEXT_STEP_4C_OFFSET) })
            .unwrap_or(-1);
        let mms_done = mms
            .and_then(|m| unsafe { safe_read_u8(m + MOVEMAPSTEP_DONE_FLAG_50_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        let mms_hold = mms
            .and_then(|m| unsafe { safe_read_i32(m + MOVEMAPSTEP_HOLD_TIMER_270_OFFSET) })
            .unwrap_or(0);
        let mms_cd = mms
            .and_then(|m| unsafe { safe_read_i32(m + MOVEMAPSTEP_COUNTDOWN_100_OFFSET) })
            .unwrap_or(-1);
        let mms_req248 = mms
            .and_then(|m| unsafe { safe_read_i32(m + MOVEMAPSTEP_FINALIZE_REQ_248_OFFSET) })
            .unwrap_or(-1);
        // Same-session reload advance gate: state-18 disassembly shows
        // MoveMapStep::STEP_MoveMap advances to Cleanup/Finish through the native gate at +0x4b8.
        // The failing reload has gate=1/0 while movement is still false, then Cleanup/Finish destroys
        // WorldChrMan via InGameStep::_Common_Finalize. Hold only that advance bit low during the active
        // reload handoff, and release it as soon as the current reload epoch proves movement.
        let reload_epoch = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
        let movement_proven_for_reload = crate::compat::CAN_MOVE_CONFIRMED.load(Ordering::SeqCst)
            && crate::compat::MOVE_PROBE_EPOCH.load(Ordering::SeqCst) == reload_epoch;
        // While the outgoing-teardown drive is active, do not clear the +0x4b8 advance gate. Blocking Cleanup/Finish here is exactly what keeps the
        // reused in-place world's WorldChrMan alive (the ~5x-heavier render); with the outgoing world torn
        // down first the reload builds fresh and this hold must not fire. Re-engages on fail-soft.
        if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            == SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
            && reload_epoch > 0
            && !movement_proven_for_reload
            && mms_step == 18
            && !crate::compat::gating::outgoing_teardown_suppresses_holds()
            && let Some(mms_ptr) = mms
        {
            let old_gate =
                unsafe { safe_read_u8(mms_ptr + MOVEMAPSTEP_ADVANCE_GATE_LO_4B8_OFFSET) }
                    .unwrap_or(0);
            if old_gate != 0 {
                unsafe {
                    *((mms_ptr + MOVEMAPSTEP_ADVANCE_GATE_LO_4B8_OFFSET) as *mut u8) = 0;
                }
                let n = SYSTEM_QUIT_QUICKLOAD_MMS4B8_HOLD_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                if n <= 8 || n.is_power_of_two() {
                    append_autoload_debug(format_args!(
                        "AUTOLOAD-HANDOFF MMS4B8 HOLD #{n}: epoch={reload_epoch} ig_d8={ig_d8} mms_step={mms_step} old_gate={old_gate}; blocking Cleanup/Finish until movement proof"
                    ));
                }
            }
        }
        // Ending-request diagnostic. STEP_MoveMap walks the child
        // to its -1 terminal only while the advancer (0x140afbeb0; 1.16.1 dump FUN_140afa7c0) sets
        // menuData+0x5e (cVar10 = an
        // ending/load-completion condition). If 0x5e stays 0 on a re-load, the child parks at resident
        // step 18 and the InGameStep parent (finished == MoveMapStep+0x48==-1) waits forever. Read the
        // output (0x5e) + the two easy inputs (return-title byte 0x5d, force-flag 0x3d8c740, 1.16.2
        // 0x3d856a0) + the parent
        // step (InGameStep+0x48/+0x4c) so the next repro names why the ending request never fires.
        let ig_pstep = ig_ptr
            .and_then(|ig| unsafe { safe_read_i32(ig + INGAMESTEP_STEP_STATE_OFFSET) })
            .unwrap_or(-1);
        let ig_pnext = ig_ptr
            .and_then(|ig| unsafe { safe_read_i32(ig + INGAMESTEP_NEXT_STATE_OFFSET) })
            .unwrap_or(-1);
        let menudata = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                module_base,
                CS_MENU_MAN_GLOBAL_RVA,
                "CS_MENU_MAN_GLOBAL_RVA",
            ))
        }
        .filter(|&m| m > 0x10000)
        .and_then(|m| unsafe { safe_read_usize(m + CS_MENU_MAN_MENU_DATA_OFFSET) })
        .filter(|&d| d > 0x10000);
        let md_5d = menudata
            .and_then(|d| unsafe { safe_read_u8(d + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        let md_5e = menudata
            .and_then(|d| unsafe { safe_read_u8(d + CS_MENU_DATA_ENDING_FLAG_5E_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        let ending_force = unsafe {
            safe_read_u8(er_game_base::mem::game_data_addr(
                module_base,
                ENDING_REQUEST_FORCE_FLAG_RVA,
                "ENDING_REQUEST_FORCE_FLAG_RVA",
            ))
        }
        .map(|b| b as i32)
        .unwrap_or(-1);
        // Remaining cVar10 ending-request inputs read straight off GameMan (the load-in signals): 0xb7c,
        // 0xb7d, warpRequested@0x10. On a good load one is 1; on the stuck re-load they should reveal the
        // stale one. gm is the live GameMan ptr from the outer guard; safe_read guards a bad offset.
        let gb7c = unsafe { safe_read_u8(gm + GAME_MAN_ENDING_FLAG_B7C_OFFSET) }
            .map(|b| b as i32)
            .unwrap_or(-1);
        let gb7d = unsafe { safe_read_u8(gm + GAME_MAN_ENDING_FLAG_B7D_OFFSET) }
            .map(|b| b as i32)
            .unwrap_or(-1);
        let gwarp = unsafe { safe_read_u8(gm + GAME_MAN_WARP_REQUESTED_10_OFFSET) }
            .map(|b| b as i32)
            .unwrap_or(-1);
        // cVar10 rising edge -- the decision instant, which MMS-cleanup samples ~2s too late.
        // `menuData+0x5e` is `cVar10`, written every frame by the ending-request evaluator; only a 1
        // lets the MoveMap child leave the resident STEP_MoveMap(18), and leaving 18 is the teardown
        // (run br-20260905-022413-272e). At the Cleanup edge every input already reads zero, because a
        // transient input is consumed by then; sampling on the 0->1 edge catches them while they hold.
        // Not gated on a switch phase: the boot load is the negative control.
        let session_proto = {
            let manager = er_game_base::mem::read_global_ptr(
                module_base,
                er_game_base::rva::CS_SESSION_MANAGER_GLOBAL_RVA,
                "CS_SESSION_MANAGER_GLOBAL_RVA",
            );
            if manager == null {
                -1
            } else {
                unsafe { safe_read_i32(manager + CS_SESSION_MANAGER_PROTOCOL_STATE_10_OFFSET) }
                    .unwrap_or(-1)
            }
        };
        // Keep the intermediates: `event_man == null`, `deadReset == null` and a faulted state read
        // must not collapse into one `-1`, which reads as "measured, and not the ending value 2". In
        // the run of 2026-09-06 09:59:14 the rise that killed a loaded world read `rt5d=0 warp=0 b7c=0
        // b7d=0 force=0 session_proto=6 dead_reset=-1`; `CSEzSelectBot::IsBotEnabled` reads the
        // `EnableBot` debug property (false on retail), so dead_reset is the only live candidate.
        let (dead_reset, dead_reset_em, dead_reset_ptr) = {
            let event_man = er_game_base::mem::read_global_ptr(
                module_base,
                er_game_base::rva::CS_EVENT_MAN_GLOBAL_RVA,
                "CS_EVENT_MAN_GLOBAL_RVA",
            );
            if event_man == null {
                (-1, null, null)
            } else {
                let state = unsafe {
                    safe_read_usize(event_man + CS_EVENT_MAN_DEAD_RESET_10_OFFSET)
                }
                .unwrap_or(null);
                let value = if state > 0x10000 {
                    unsafe { safe_read_i32(state + CS_EVENT_DEAD_RESET_STATE_8_OFFSET) }
                        .unwrap_or(-1)
                } else {
                    -1
                };
                (value, event_man, state)
            }
        };
        let prev_5e = CVAR10_LAST.swap(md_5e, Ordering::SeqCst);
        if md_5e == 1 && prev_5e == 0 {
            let n = CVAR10_RISE_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            append_autoload_debug(format_args!(
                "CVAR10 RISE #{n}: menuData+0x5e 0->1 -- the ending request the MoveMap child acts on.                  INPUTS AT THIS INSTANT: rt5d={md_5d} warp={gwarp} b7c={gb7c} b7d={gb7d}                  force={ending_force} session_proto={session_proto}(WaitReload={SESSION_PROTOCOL_STATE_WAIT_RELOAD})                  dead_reset={dead_reset}(ending={DEAD_RESET_STATE_ENDING} eventman=0x{dead_reset_em:x} deadreset=0x{dead_reset_ptr:x})                  [unmeasurable from here: CSEzSelectBot::IsBotEnabled].                  STATE: phase={} ig_pstep={ig_pstep} ig_pnext={ig_pnext}",
                SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            ));
        }
        let csm6b0 = menu_man
            .and_then(|m| unsafe { safe_read_u8(m + CS_MENU_MAN_FIELD_6B0_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        let lsmode = menu_man
            .and_then(|m| unsafe { safe_read_u8(m + CSMENUMAN_LOADINGSCREEN_MODE_728_OFFSET) })
            .map(|b| b as i32)
            .unwrap_or(-1);
        let gm_bf5 = unsafe { safe_read_u8(gm + GAME_MAN_LOADING_SCREEN_TEXT_STATE_BF5_OFFSET) }
            .map(|b| b as i32)
            .unwrap_or(-1);
        let delay_delete = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                module_base,
                CS_DELAY_DELETE_MAN_GLOBAL_RVA,
                "CS_DELAY_DELETE_MAN_GLOBAL_RVA",
            ))
        }
        .unwrap_or(0);
        let dd40 = if delay_delete != null {
            unsafe { safe_read_i32(delay_delete + CS_DELAY_DELETE_PENDING_40_OFFSET) }.unwrap_or(-1)
        } else {
            -1
        };
        let dd54 = if delay_delete != null {
            unsafe { safe_read_u8(delay_delete + CS_DELAY_DELETE_FINALIZE_54_OFFSET) }
                .map(|b| b as i32)
                .unwrap_or(-1)
        } else {
            -1
        };
        let (world_chr_man, main_player) =
            if let Ok(world_chr_man) = unsafe { eldenring::cs::WorldChrMan::instance_mut() } {
                (
                    world_chr_man as *mut _ as usize,
                    world_chr_man
                        .main_player
                        .as_ref()
                        .map(|p| p.as_ptr() as usize)
                        .unwrap_or(0),
                )
            } else {
                (0, 0)
            };
        // Ending-request recovery for the cross-character switch stall. A genuine switch's return-title
        // suppresses the quit-save (no-save-on-quit by design), so none of cVar10's inputs
        // (b7c/b7d/force/warp/rt5d) are set, the advancer 0x140afbeb0 never writes menuData+0x5e=1,
        // and the old world's MoveMapStep child parks at STEP_MoveMap(18): the InGameStep parent (step 7)
        // waits forever on MoveMapStep+0x48 != -1, so the world never tears down (the switched-from char
        // stays resident, mms_step pinned at 18, end5e=0, rt5d=0, b7c1=1, blocks>0 -- the exact runtime
        // signature captured live). Differentiator (RE): an advancing child has menuData+0x5d(rt5d)==1;
        // the stuck child has rt5d==0. So drive rt5d=1 -> the advancer computes cVar10=1 -> writes 0x5e=1
        // -> STEP_MoveMap walks the child 18->Cleanup(19)->Finish(20)->-1, tearing down the old world so
        // the clean-title autoload of the picked slot proceeds via the proven boot path. Then clear rt5d
        // the frame the child leaves 18, before the ~4s resident-world bounce a lingering rt5d triggers via
        // CheckReturnToTitle (constants_return_title.rs). This is distinct from bc4 (the 1st teardown flag): the
        // suppressed quit-save that would pump bc4->3 and set 0x5d never runs, so we supply the
        // ending-request input directly. Gate on the exact stuck signature + a sustained streak so a
        // healthy load (leaves 18 in a few frames) never trips it. The same signature appears after
        // Continue/SetState5 during AUTOLOAD_HANDOFF (run samechar-3x-settledgate-20260719-053409), so
        // the recovery covers the whole active switch phase. It never runs at boot idle: setting 0x5d
        // outside an active switch tears down the boot world. ENDING_REQUEST_SET_COUNT is the semaphore.
        if let Some(md) = menudata {
            let quickload_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
            let active_switch_phase =
                quickload_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED;
            // FINALIZE-forcing disabled (user 2026-07-21): see the in-world FINALIZE drive above -- the
            // menuData+0x5d finalize-forcing is not the vanilla path; disable it so the load follows vanilla.
            const FINALIZE_FORCING_ENABLED: bool = false;
            let stuck_mms18 = FINALIZE_FORCING_ENABLED
                && active_switch_phase
                && ig_d8 == INGAMESTEP_REQUEST_CODE_MOVEMAP_PENDING
                && mms_step == MOVEMAPSTEP_STEP_MOVEMAP_INDEX
                && md_5e == 0
                && md_5d == 0
                && mms_b7c1 == 1
                && mms_blocks > 0;
            if stuck_mms18 {
                let streak = ENDING_REQUEST_STALL_STREAK.fetch_add(1, Ordering::SeqCst) + 1;
                if streak >= ENDING_REQUEST_STALL_RELEASE_FRAMES
                    && ENDING_REQUEST_SET
                        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    let n = ENDING_REQUEST_SET_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                    // Drive rt5d=1 -- the non-warp finalize input load1 uses. Run 20260720-101944: LOAD1 completes
                    // mms18->19(cleanup)->20(finish) with rt5d/end5e=1 and warp=0, while LOAD2 arrives at
                    // mms18 with all cVar10 inputs 0 (warp consumed + our handoff over-cleared 0x5d/0x5e)
                    // and freezes at finalize case 0 (present but frozen; 463 move-input frames, 4 moved).
                    // Setting menuData+0x5d=1 makes the advancer 0x140afbeb0 compute cVar10=1 and write
                    // 0x5e=1, walking the child 18->19->20 the same non-warp way load1 does -- no case-8
                    // re-warp (warp stays native-owned/cleared, so no warp-reload teardown loop). The
                    // ending-latch-residual-clear below clears rt5d the frame mms leaves 18, preventing the
                    // ~4s CheckReturnToTitle bounce. One-shot per stall (ENDING_REQUEST_SET latch).
                    unsafe {
                        *((md + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) as *mut u8) = 1;
                    }
                    append_autoload_debug(format_args!(
                        "MMS18 RT5D DRIVE #{n}: drove menuData+0x5d=1 at mms18 stall (streak={streak} phase={quickload_phase} end5e=0 rt5d=0 b7c1=1 blocks={mms_blocks}) -- non-warp finalize driver (load1 path); warp left native-owned"
                    ));
                }
            } else {
                // Why-not diagnostic: load2 sits frozen at mms18/finalize-0 but the rt5d drive above did
                // not fire, so one of stuck_mms18's sub-conditions is false. Log each one (throttled);
                // b7c1==1/blocks>0 come from the cross-char switch stall and may not hold for the
                // boot-reload freeze. Fires only at the
                // frozen mms18 signature (present, ig_d8 pending) so healthy loads stay quiet.
                if mms_step == MOVEMAPSTEP_STEP_MOVEMAP_INDEX
                    && player_present
                    && ig_d8 == INGAMESTEP_REQUEST_CODE_MOVEMAP_PENDING
                {
                    let w = ENDING_REQUEST_WHYNOT_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                    let epoch_dbg =
                        SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
                    if w <= 40 || w.is_multiple_of(10) {
                        append_autoload_debug(format_args!(
                            "MMS18 RT5D DRIVE WHY-NOT #{w} epoch={epoch_dbg}: stuck_mms18=false at frozen mms18 -- active_switch={active_switch_phase}(phase={quickload_phase}) ig_d8={ig_d8} md_5e={md_5e} md_5d={md_5d} b7c1={mms_b7c1} blocks={mms_blocks} (drive needs active_switch && ig_d8==1 && md_5e==0 && md_5d==0 && b7c1==1 && blocks>0)"
                        ));
                    }
                }
                ENDING_REQUEST_STALL_STREAK.store(0, Ordering::SeqCst);
                if ENDING_REQUEST_SET.load(Ordering::SeqCst) == 1
                    && mms_step != MOVEMAPSTEP_STEP_MOVEMAP_INDEX
                {
                    ENDING_REQUEST_SET.store(0, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "MMS18 NATIVE-WARP OBSERVE: cached mms left step 18 (mms_step={mms_step}); native owns warp_requested autoclear"
                    ));
                }
            }
        }
        let mms_disp = mms.unwrap_or(0);
        let mms_step_pub = if mms.is_some() && mms_step >= 0 {
            mms_step as usize
        } else {
            usize::MAX
        };
        let prev_mms_step = SWITCH_ORACLE_MMS_STEP.swap(mms_step_pub, Ordering::SeqCst);
        let mms_step_changed = prev_mms_step != mms_step_pub;
        SWITCH_ORACLE_REQUEST_CODE.store(ig_d8, Ordering::SeqCst);
        // Publish the MoveMapStep finalize substate (+0x12a) so the loading-bar move map phase shows
        // its real native sub-progression (0..9) instead of coarse proxies.
        SWITCH_ORACLE_FINALIZE_12A.store(
            if mms_disp != 0 {
                unsafe { safe_read_u8(mms_disp + MOVEMAPSTEP_FINALIZE_SUBSTATE_12A_OFFSET) }
                    .map(|v| v as i32)
                    .unwrap_or(-1)
            } else {
                -1
            },
            Ordering::SeqCst,
        );
        // b80 is `GameMan::saveState`. Publish for the loading bar, and drain the
        // FD4-IO reload's stuck residency: the reload SUBMIT/DRAIN leaves b80=3 (the resident IO buffer
        // is never consumed by the feed), and the finalize case-7 gate (1.16.1 dump FUN_14067a170 ==
        // saveState==0)
        // waits on it forever. Force b80->0 only at the exact stuck signature -- AUTOLOAD_HANDOFF,
        // MoveMapStep step 18, finalize substate live (1..=9), b80==3 resident, player present (world
        // genuinely resident+live) -- so a healthy load (b80 already draining) is never touched.
        // Marker-gated (er-quickload-reload-drainb80.txt) for A/B against the stuck baseline.
        let b80_now = if gm != null {
            unsafe { safe_read_i32(gm + GAME_MAN_SAVE_STATE_B80_OFFSET) }.unwrap_or(-1)
        } else {
            -1
        };
        SWITCH_ORACLE_B80.store(b80_now, Ordering::SeqCst);
        let finalize_now = SWITCH_ORACLE_FINALIZE_12A.load(Ordering::SeqCst);
        // Early b73 hold -- the root fix, found by RE, for the native revert to title after the
        // MoveMap finish. GameMan+0xb73 is the quit-save return-title latch our System->Quit sets
        // (1.16.1 dump FUN_14067a490); it persists into the reload's world, and the MoveMapStep
        // ending evaluator 0x140afbeb0 -> 1.16.1 dump FUN_140679460
        // (= b73 && !savePopup && bc4!=3) latches session-end into CSMenuMan.menuData+0x5e at load2's
        // MoveMap entry -> STEP_EndFlow -> SetState 6->2 revert. The case-7 drain below clears b73
        // only at finalize (mms18), after the evaluator latched, so clear it continuously from reload
        // commit (FRESH_DESER_DONE=1). Safe: post-SetState5 the quit->return-title intent is already
        // fulfilled, and nothing legitimately re-sets b73 during the stream (auto-save touches
        // saveRequested, not b73). Gated only on a committed switch reload.
        if gm != null && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 1 {
            let b73 = unsafe { safe_read_u8(gm + GAME_MAN_SAVE_REQUEST_COMPANION_B73_OFFSET) }
                .unwrap_or(0);
            if b73 != 0 {
                unsafe { *((gm + GAME_MAN_SAVE_REQUEST_COMPANION_B73_OFFSET) as *mut u8) = 0 };
                let n = RELOAD_B73_HOLD_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                if n <= 8 || n.is_power_of_two() {
                    append_autoload_debug(format_args!(
                        "reload-b73-hold #{n}: cleared GameMan+0xb73 return-title latch (mms_step={mms_step} finalize={finalize_now}) BEFORE the MoveMapStep ending evaluator can latch session-end -- keeps the reloaded world"
                    ));
                }
            }
            // Ending-latch residual clear. The MoveMapStep ending evaluator (`0x140afbeb0`; 1.17
            // `FUN_140afb9f0`, 1.16.2 `FUN_140afa6d0`; pairing proof on
            // `CS_MENU_DATA_ENDING_FLAG_5E_OFFSET`) writes menuData+0x5e = cVar10 each frame, and
            // cVar10=1 drives the MoveMap finalize (walk field25_0x12a 0..8; case 8 advances 18->19 and
            // consumes warpRequested). Clearing it while warpRequested==1 sabotages the finalize; after
            // case 8 consumes the warp, md5e stays 1 as a residual. So clear only when warpRequested==0.
            // Do not also gate on mms_step/player: the residual persists after the child is torn down
            // (mms==-1) with the player briefly gone (run 1707).
            //
            // This clear does not prevent the 6->2 revert (measured 2026-09-04): across all 779
            // CSMenuMan global loads per image the only reader of menuData+0x5e is
            // `AddEntry(SummonMsgQueue*, SummonMsgData*)`. The revert's decider is `STEP_GameStepWait`
            // (1.16.2 `0x140b0cde0` / 1.17 `FUN_140b0e480`): `InGameStep+0xd8 == 0 && GameMan+0xb7c ==
            // 0 && GameMan+0xb7d == 0`.
            let warp_req =
                unsafe { safe_read_u8(gm + GAME_MAN_WARP_REQUESTED_10_OFFSET) }.unwrap_or(1);
            if warp_req == 0
                && let Some(md) = (unsafe {
                    safe_read_usize(er_game_base::mem::game_data_addr(
                        module_base,
                        CS_MENU_MAN_GLOBAL_RVA,
                        "CS_MENU_MAN_GLOBAL_RVA",
                    ))
                })
                .filter(|&m| m > PAB_MIN_HEAP_PTR)
                .and_then(|m| unsafe { safe_read_usize(m + CS_MENU_MAN_MENU_DATA_OFFSET) })
                .filter(|&m| m > PAB_MIN_HEAP_PTR)
            {
                let e5 =
                    unsafe { safe_read_u8(md + CS_MENU_DATA_ENDING_FLAG_5E_OFFSET) }.unwrap_or(0);
                let d5 = unsafe { safe_read_u8(md + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) }
                    .unwrap_or(0);
                if e5 != 0 || d5 != 0 {
                    unsafe {
                        *((md + CS_MENU_DATA_ENDING_FLAG_5E_OFFSET) as *mut u8) = 0;
                        *((md + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) as *mut u8) = 0;
                    }
                    let n = RELOAD_ENDING_LATCH_HOLD_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                    if n <= 8 || n.is_power_of_two() {
                        append_autoload_debug(format_args!(
                            "reload-ending-latch-residual-clear #{n}: warp consumed (warp=0), cleared menuData+0x5e={e5}/+0x5d={d5} residual (mms_step={mms_step} finalize={finalize_now}) -- prevents the post-warp return-to-title revert"
                        ));
                    }
                }
            }
        }
        // Unblock the finalize case-7->8 gate on the warm reload. The gate is (1.16.1 dump names)
        // FUN_14067a170() (== saveState==0) && !ShouldSave() (saveRequested==0) && !FUN_140679460()
        // (b73==0) && FUN_140a9ceb0(CSRemo). Fire at the exact stuck signature and satisfy the two
        // GameMan-owned conditions we control: (a) drain b80 (== save_state) 3->0 (the reload's
        // resident IO buffer, never consumed by the feed), and (b) clear saveRequested -- the reload's
        // SetState5/advancer autosave (the reload must not autosave; only an explicit user save
        // writes). Both are re-applied each frame since the native advancer re-sets them. Gated on the
        // stuck signature (world resident+live at mms18 finalize 1..9, AUTOLOAD_HANDOFF) so a healthy
        // load is never touched.
        if gm != null
            && mms_step == MOVEMAPSTEP_STEP_MOVEMAP_INDEX
            && (1..=9).contains(&finalize_now)
            && player_present
            && SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
                == SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
        {
            if b80_now == FULLREAD_B80_RESIDENT {
                unsafe {
                    *((gm + GAME_MAN_SAVE_STATE_B80_OFFSET) as *mut i32) =
                        GAME_MAN_SAVE_STATE_IDLE;
                }
            }
            let mut cleared_save = false;
            if let Ok(gm_typed) = unsafe { eldenring::cs::GameMan::instance_mut() } {
                cleared_save = er_save_loader::GameManSaveAccess::save_requested(gm_typed);
                er_save_loader::GameManSaveAccess::set_save_requested(gm_typed, false);
            }
            // Clear the b73 save-request companion (1.16.1 dump FUN_140679460 = b73 && menu_gate &&
            // bc4!=3): our
            // return-title request set it for the switch teardown and it lingers (level flag, nothing
            // resets it), keeping the case-7 !FUN_140679460() condition false. Runtime-confirmed b73=1
            // at the finalize-7 stall.
            let b73_was = unsafe { safe_read_u8(gm + GAME_MAN_SAVE_REQUEST_COMPANION_B73_OFFSET) }
                .unwrap_or(0);
            if b73_was != 0 {
                unsafe { *((gm + GAME_MAN_SAVE_REQUEST_COMPANION_B73_OFFSET) as *mut u8) = 0 };
            }
            // Mark the finalize as effectively done once it reaches WARP/SERVER FINALIZE (8) so the
            // post-finish stable-proof can hold the world immediately (the world reverts before the
            // 60-frame move probe could latch can_move).
            if finalize_now >= 8 {
                SYSTEM_QUIT_RELOAD_FINALIZE_DONE_EPOCH.store(
                    SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
            }
            let n = RELOAD_DRAIN_B80_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            if n <= 8 || n.is_power_of_two() {
                append_autoload_debug(format_args!(
                    "reload-drain-b80: unblock case-7 at mms18 finalize={finalize_now} b80={b80_now}->0 save_requested_was={cleared_save}->0 b73_was={b73_was}->0 (world resident+live) #{n}"
                ));
            }
        }
        SWITCH_ORACLE_PLAYER_PRESENT.store(usize::from(player_present), Ordering::SeqCst);
        SWITCH_ORACLE_MENU_JOB_PRESENT.store(usize::from(menu_job != 0), Ordering::SeqCst);
        SWITCH_ORACLE_LOADING_FIELD10.store(loading_screen_field10, Ordering::SeqCst);
        SWITCH_ORACLE_LOADING_FIELD11.store(loading_screen_field11, Ordering::SeqCst);
        SWITCH_ORACLE_MMS_B7C1.store(mms_b7c1, Ordering::SeqCst);
        SWITCH_ORACLE_MMS_BLOCKS.store(mms_blocks, Ordering::SeqCst);
        let bc4v = return_title_job_predicate_bc4;
        let stable =
            player_present && ig_d8 == INGAMESTEP_REQUEST_CODE_STABLE_IN_WORLD && menu_job != 0;
        let sf = if stable {
            let v = SWITCH_ORACLE_STABLE_FRAMES.fetch_add(1, Ordering::SeqCst) + 1;
            SWITCH_ORACLE_MAX_STABLE_FRAMES.fetch_max(v, Ordering::SeqCst);
            v
        } else {
            SWITCH_ORACLE_STABLE_FRAMES.store(0, Ordering::SeqCst);
            0
        };
        let peak = SWITCH_ORACLE_MAX_STABLE_FRAMES.load(Ordering::SeqCst);
        // Post-finish stable-proof: hold the reloaded world (phase->idle) so the native InGameStep does
        // not revert to title after the MoveMap finish. Trigger on movement proven (can_move latched)
        // for this reload epoch, which latches right after the finalize and before the ~1.4s
        // post-finish revert, or on 30 stable frames as a fallback. The latch is per reload epoch, not
        // FRESH_DESER_DONE, which own_load consumes at commit.
        let reload_epoch_now =
            SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
        let can_move_for_reload = reload_epoch_now > 0
            && crate::compat::CAN_MOVE_CONFIRMED.load(Ordering::SeqCst)
            && crate::compat::MOVE_PROBE_EPOCH.load(Ordering::SeqCst) == reload_epoch_now;
        // Finalize effectively done this reload epoch (reached WARP/SERVER FINALIZE) -- hold now, before
        // the post-finish revert, while the player is still present.
        let finalize_done_for_reload = reload_epoch_now > 0
            && SYSTEM_QUIT_RELOAD_FINALIZE_DONE_EPOCH.load(Ordering::SeqCst) == reload_epoch_now
            && player_present;
        if (finalize_done_for_reload || sf >= 30 || can_move_for_reload)
            && reload_epoch_now > 0
            && SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
                >= SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
            && SYSTEM_QUIT_STABLE_PROOF_EPOCH.swap(reload_epoch_now, Ordering::SeqCst)
                != reload_epoch_now
        {
            SYSTEM_QUIT_QUICKLOAD_PHASE.store(SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE, Ordering::SeqCst);
            // Do not clear GameMan+0xb78 here. RE-confirmed (InGameStep::STEP_MoveMap_Update
            // @0x140aec810 + orchestrator FUN_140afb970, both 1.16.1 dump names):
            // b78
            // (requestedSaveSlotLoad) is the MoveMap warp target the finalize (case 8) consumes to load
            // the destination block and rebuild the player; STEP_MoveMap_Update skips the map load when
            // the destination BlockId is 0xffffffff, which is what happens if b78 was cleared to -1
            // before the warp issues its load. This block fires at finalize>=8, the warp window, so
            // clearing b78 here tears the world down at Cleanup with nothing to reload (runtime
            // af27ec75: +84315 clear -> +84746 player gone). The native warp consumes and autoclears
            // b78 itself; leave it armed. Clearing save_requested is safe (it is not the destination and it
            // satisfies the case-7 ShouldSave gate); phase->idle only stops our re-drive.
            if let Ok(gm_typed) = unsafe { eldenring::cs::GameMan::instance_mut() } {
                er_save_loader::GameManSaveAccess::set_save_requested(gm_typed, false);
            }
            append_autoload_debug(format_args!(
                "system-quit-quickload: post-finish stable proof OK (can_move={can_move_for_reload} sf={sf}) epoch={reload_epoch_now} slot={slot} player_present={player_present} ig_d8={ig_d8} -> phase IDLE, cleared save_requested; b78 KEPT ARMED as the warp target (native finalize consumes+autoclears it) so the destination reloads instead of reverting"
            ));
        }
        // Break a stale `TITLE_OWNER_SEEN` latch. The stable-proof reset above is the only path back
        // to `PHASE_IDLE` and needs `phase >= AUTOLOAD_HANDOFF`, so a switch torn down after
        // `TITLE_OWNER_SEEN` would keep `active_switch` true and the load-job Run guard up for the
        // rest of the process (run br-20260904-181251-0586: `Load Character from File` became a
        // silent no-op). A live player plus a pending in-world MoveMap request plus no menu job
        // contradicts `TITLE_OWNER_SEEN` (at the title there is no player), so drop the latch to
        // idle. Debounced over consecutive ticks; touches no GameMan state.
        {
            let phase_now = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
            let stale_shape = phase_now == SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN
                && player_present
                && ig_d8 == INGAMESTEP_REQUEST_CODE_MOVEMAP_PENDING
                && menu_job == 0;
            if stale_shape {
                let held = SWITCH_PHASE_TITLE_OWNER_SEEN_STALE_TICKS.fetch_add(1, Ordering::SeqCst)
                    + 1;
                if held == SWITCH_PHASE_TITLE_OWNER_SEEN_STALE_TICK_THRESHOLD {
                    SYSTEM_QUIT_QUICKLOAD_PHASE
                        .store(SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE, Ordering::SeqCst);
                    SWITCH_PHASE_TITLE_OWNER_SEEN_STALE_RESETS.fetch_add(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "system-quit-quickload: STALE TITLE_OWNER_SEEN LATCH BROKEN after {held} consecutive ticks -- phase was {phase_now} (title-owner-seen) while the world is up (player={player_present} ig_d8={ig_d8} pstep={ig_pstep}/{ig_pnext} menu_job=0x{menu_job:x}), which cannot both be true; phase -> IDLE so the load-job Run guard lifts and Load Character from File stops being a no-op. No GameMan state touched."
                    ));
                }
            } else {
                SWITCH_PHASE_TITLE_OWNER_SEEN_STALE_TICKS.store(0, Ordering::SeqCst);
            }
        }
        let n = SWITCH_ORACLE_TICK.fetch_add(1, Ordering::SeqCst) + 1;
        let dropped = !stable && peak >= 30;
        // On the second load (in_world), flip the map-mount guard each tick (cooldown-bounded, self-
        // limiting once the map mounts) so the game re-enqueues the skipped map mount+bind and the block
        // cap +0x90 is repopulated -> world reaches readiness. Runs every tick (before the periodic emit).
        crate::compat::trace::map_mount_guard_flip_tick(
            IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES,
            mms_step,
            sf as i64,
        );
        if n <= 10
            || n.is_multiple_of(30)
            || matches!(sf, 1 | 60 | 300 | 600)
            || dropped
            || mms_step_changed
        {
            let cls = if peak >= 300 {
                "LOADED_STABLE"
            } else if dropped {
                "DROPPED(bounce/reload)"
            } else if bc4v == 1 && ig_d8 == INGAMESTEP_REQUEST_CODE_MOVEMAP_PENDING && mms.is_some()
            {
                // bc4=1 + requestCode=1 + a live MoveMapStep child = the 3rd-load softlock: InGameStep
                // step 7 waiting on the child that never finishes. mms_step names the exact stuck point.
                "MMS-CHILD-STALL(step7 waiting on child)"
            } else if bc4v == 1 {
                "bc4=1(save/teardown pending)"
            } else {
                "in-progress"
            };
            // The stuck block's vtable as a module RVA -> look it up in the dump to RE the
            // vtable[0x10] load-state getter that returns null (why the legacy load is never created).
            let blk_vt_rva = mms_blk_vt.saturating_sub(module_base);
            append_autoload_debug(format_args!(
                "SWITCH-ORACLE #{n}: slot={slot} bc4={bc4v} player={player_present} ig_d8={ig_d8} pstep={ig_pstep}/{ig_pnext} menu_job=0x{menu_job:x} csm6b0={csm6b0} lsmode={lsmode} ls10={loading_screen_field10} ls11={loading_screen_field11} gm_bf5={gm_bf5} dd=0x{delay_delete:x} dd40={dd40} dd54={dd54} wcm=0x{world_chr_man:x} mainp=0x{main_player:x} stable_frames={sf} peak={peak} mms=0x{mms_disp:x} mms_step={mms_step}({}) next={mms_next} fin12a={finalize_now} epoch={reload_epoch_now} done50={mms_done} gate={mms_gate_lo}/{mms_gate_hi} end5e={md_5e} rt5d={md_5d} force={ending_force} b7c={gb7c} b7d={gb7d} warp={gwarp} hold270=0x{mms_hold:x} cd100={mms_cd} req248={mms_req248} b7c1={mms_b7c1} blocks={mms_blocks} curblk=0x{mms_cur_block:x} b798=0x{mms_b798:x} b79c=0x{mms_b79c:x} blk_found={mms_block_found} blk_ls=0x{mms_blk_ls:x} blk_2c={mms_blk_2c} blk_2d={mms_blk_2d} blk_35={mms_blk_35}{mms_blk_phase2} ar_wanted={mms_ar_wanted} ar_state={mms_ar_state} ar_bres={mms_ar_bres} fc_present={mms_fc_present} fc_notloaded={mms_fc_notloaded} fc_stuck=[{mms_fc_stuck}] blk_vt_rva=0x{blk_vt_rva:x} ll_size={ll_size} ll_fcap=0x{ll_fcap:x} ll_path='{ll_path}' ow_cnt={mms_ow_count} ow=[{mms_ow_areas}] blk_areas=[{mms_block_areas}] phase={} -- {cls}",
                movemapstep_step_name(mms_step),
                SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            ));
            // Probe (reliable): fire the EBL mount census the moment world RES wait (mms_step 3) is reached
            // on a second load, from this always-ticking oracle (the WORLDRES-GETTER is silent some loads).
            // One-shot; emits the `EBL-MOUNT-CENSUS DONE` measurement semaphore -> the monitor tears down 1s
            // after that exact line. m28 absent in the registry => mount step skipped; m28 present but the
            // block cap +0x90 still null => bind step skipped -- discriminates where the warm-reload guard is.
            // Census is the measurement mode (fix disabled via the marker); when the guard-flip fix is
            // active it is off, so its done line does not trigger a premature census-teardown.
            if mms_step == 3
                && IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES
                && !crate::compat::trace::blockres_stalecap_fix_enabled()
            {
                crate::compat::trace::run_ebl_mount_census("oracle-mms3");
            }
        }
        // Restore bc4 after the final functor. bc4 is forced to ready(3) at the return-title request only
        // to fire the final functor without a quit-save; once it fired (FINAL_FUNCTOR_CALL_COUNT>0) put
        // it back to 0, or it keeps clearing the incoming world's STEP_MoveMap advance gate (+0x4b8;
        // 1.16.1 dump FUN_140679010 reads bc4). Not the step-18 stall fix: that child parks with the
        // gate ready at bc4=0 and cd100 frozen, a task-starvation freeze. Keyed on the functor
        // one-shot; game thread; `gm` non-null per outer guard.
        let post_continue_stable_pending_for_bc4 = SYSTEM_QUIT_QUICKLOAD_PHASE
            .load(Ordering::SeqCst)
            >= SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
            && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst) != 0
            && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 0;
        let bc4_ready_done = bc4v == GAME_MAN_RETURN_TITLE_JOB_PREDICATE_READY
            && (SYSTEM_QUIT_RETURN_TITLE_FINAL_FUNCTOR_CALL_COUNT.load(Ordering::SeqCst) > 0
                || post_continue_stable_pending_for_bc4);
        if bc4_ready_done {
            unsafe {
                *((gm + GAME_MAN_RETURN_TITLE_JOB_PREDICATE_BC4_OFFSET) as *mut i32) = 0;
            }
            return_title_job_predicate_bc4 = 0;
            let n = SYSTEM_QUIT_LOAD3_FINALIZE_CLEAR_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            if n <= 5 || n.is_multiple_of(60) {
                let source = if post_continue_stable_pending_for_bc4 {
                    "post-Continue stable wait"
                } else {
                    "final functor fired"
                };
                append_autoload_debug(format_args!(
                    "system-quit-quickload: restored bc4->0 after {source} #{n} (bc4=READY had done its return-title job; cleared so it does not gate the incoming world's STEP_MoveMap)"
                ));
            }
        }
    }
    // Post-commit dormancy. This per-frame switch block (b78 re-arm guard + disableSaveMenu clear +
    // save-gate diagnostic) writes game state every frame. Once the picked slot's load has committed
    // (FRESH_DESER_DONE=1, set by the feed/continue_confirm, cleared when a new switch arms), the native
    // continue_confirm->SetState5 stream is building the session on worker threads, and per-frame writes
    // racing it are the likely cause of the bc4-freeze / post-load bounce / stream hard-freeze. So the
    // block goes dormant once committed.
    //
    // It is also bounded by phase: the window is [RETURN_TITLE_REQUESTED, AUTOLOAD_HANDOFF) == phases
    // 2..3. FRESH_DESER_DONE alone cannot close it because it is not monotonic
    // (system_quit_repro_guards.rs re-arms it to 0 on every ProfileSelect arm, and a stuck 0 let the
    // guard write b78=-1 every frame into the load3 softlock). Past AUTOLOAD_HANDOFF the
    // SetState5/handoff owns b78. The bound did not cover the fd4io-commit black screen (that write
    // was at phase 3); the stand-down below does. On the healthy runs of 2026-08-01
    // (userdrive-b78-20260801-091449, userdrive-main-control-20260801-092134,
    // userdrive-COMMITscoped-20260801-092654) all 12 b78-guard writes were at phase 3.
    let b78_guard_quickload_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    let b78_guard_window_open = (SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
        ..SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF)
        .contains(&b78_guard_quickload_phase)
        && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 0
        && gm != null
        && slot >= OWN_STEPPER_SLOT_ZERO;
    // FD4IO ownership stand-down. In fd4io commit the switch-reload machine owns GameMan+0xb78 as
    // the warp target; forcing it to -1 there strips the destination mid-warp (STEP_MoveMap_Update
    // reads BlockId 0xffffffff, skips the map load, and the world tears down: black screen, mms=-1,
    // loading bar frozen at 1/500; run 20260731-user-eval switch #2, "kept gm_b78=-1" 650ms after
    // the commit). The in-world protection is unaffected: fd4io submit only happens post-teardown at
    // the clean title. Reset per switch by reset_switch_reload_latches.
    //
    // Scoped to commit only, not drain (A/B 2026-08-01, userdrive-b78-20260801-091449 vs
    // userdrive-main-control-20260801-092134). The drain-window -1 writes retire the load request
    // before the finalize needs the SL slot for its autosave; leaving b78 armed through drain made the
    // save dispatcher refuse that autosave with `load-job-latched-0x18+0x20` (907 of 910 calls), so
    // b72/b73 latched, the case-7 gate never opened and STEP_MoveMap looped at 18.
    let fd4io_owns_b78 = er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_PHASE
        .load(Ordering::SeqCst)
        == er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_COMMIT;
    if b78_guard_window_open && fd4io_owns_b78 {
        // Engagement semaphore: every frame the guard would have forced b78=-1 and did not. Expect 0
        // on a healthy run (run userdrive-COMMITscoped-20260801-092654): commit's own feed sets
        // FRESH_DESER_DONE=1 (own_load/loaders.rs), which closes `b78_guard_window_open` the instant
        // commit starts. It is reachable only when the deserialize has not completed 650ms past
        // commit, the black-screen timing, so 0 is not a failure and a clean run is not proof.
        let n = er_telemetry_core::counters::SWITCH_RELOAD_B78_GUARD_STANDDOWNS
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        if n <= 5 || n.is_multiple_of(120) {
            append_autoload_debug(format_args!(
                "system-quit-quickload: b78 guard STOOD DOWN #{n} -- fd4io reload phase={} (COMMIT) owns GameMan+0xb78 as the warp target through finalize; not forcing -1 (phase={} slot={slot} bc4=0x{return_title_job_predicate_bc4:x})",
                er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_PHASE.load(Ordering::SeqCst),
                SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            ));
        }
    }
    if b78_guard_window_open && !fd4io_owns_b78 {
        // GameMan+0xb78 is CS::GameMan::GetRequestedSaveSlotLoad: the per-frame MoveMapStep load
        // orchestrator (1.16.1 dump FUN_140afb970, live) reads it and, when != -1, calls
        // RequestLoadSlot(b78) to
        // load that slot in-world. So while the old world is still up (local player present) b78 must
        // stay -1 -- writing the picked slot here arms an in-world load (2026-07-01: the orchestrator
        // spun RequestLoadSlot(slot) 4600+ times). Only once the world has torn down (player absent)
        // do we set b78=slot so the clean-title autoload loads the picked slot via that same b78 ->
        // RequestLoadSlot path.
        let world_up = unsafe { PlayerIns::local_player_mut() }.is_ok();
        // Switch-2 soft-lock (game-task path). RE of the 1.16.1 dump: the switch-2 freeze is the native
        // quit-save aborting on a stale
        // `CSMenuMan->disableSaveMenu` (+0x13c): `ShouldSave` (1.16.1 dump 0x1406794c0) does
        // `if (CanShowSaveMenu()) saveRequested = 0;` and `CanShowSaveMenu` (1.16.1 dump 0x14080d150) returns
        // `GLOBAL_CSMenuMan->disableSaveMenu != 0`, so while that byte is set the quit-save returns 0
        // regardless of saveRequested/menu-gate/save_state -- `bc4` never pumps 1->2->3 and the world
        // never tears down. This is distinct from the menu gate the stall-diag below logs
        // (`FUN_14080d660` = CSMenuMan+0x80->0x290/0x298). The menu-pump path
        // (`system_quit_restore_real_system_windows`) also clears this byte, but it is not re-invoked
        // for switch 2's torn-down windows. Clear it here every frame the stall signature holds (world
        // still up and bc4 frozen at GAME_MAN_RETURN_TITLE_JOB_PREDICATE_PENDING); a no-op once 0 and on
        // switch 1. SYSTEM_QUIT_DISABLE_SAVE_MENU_CLEAR_COUNT > 0 means a switch's quit-save was gated off
        // and unblocked.
        if world_up && return_title_job_predicate_bc4 == GAME_MAN_RETURN_TITLE_JOB_PREDICATE_PENDING
        {
            let cs_menu_man = unsafe {
                safe_read_usize(er_game_base::mem::game_data_addr(
                    module_base,
                    CS_MENU_MAN_GLOBAL_RVA,
                    "CS_MENU_MAN_GLOBAL_RVA",
                ))
            }
            .unwrap_or(null);
            if cs_menu_man != null && unsafe { is_heap_aligned_ptr(cs_menu_man) } {
                let dsm = (cs_menu_man + CS_MENU_MAN_DISABLE_SAVE_MENU_OFFSET) as *mut u8;
                let prev = unsafe { core::ptr::read_volatile(dsm) };
                if prev != 0 {
                    unsafe { core::ptr::write_volatile(dsm, 0) };
                    let n = SYSTEM_QUIT_DISABLE_SAVE_MENU_CLEAR_COUNT
                        .fetch_add(1, Ordering::SeqCst)
                        + 1;
                    if n <= 5 || n.is_multiple_of(120) {
                        append_autoload_debug(format_args!(
                            "system-quit-quickload: [game-task] cleared stale CSMenuMan->disableSaveMenu (was {prev}) #{n} at switch-2 stall (world_up=true bc4=1) -- native quit-save was gated OFF via ShouldSave/CanShowSaveMenu (+0x13c); now unblocked so bc4 pumps 1->2->3 and the world tears down"
                        ));
                    }
                }
            }
        }
        // b78 guard. Force b78 = -1 the whole time the old world is up (through bc4 1 -> 2 -> 3); keying
        // on `bc4 == 1` instead would let b78 = slot leak while bc4 is 2/3 and the player is still
        // briefly present, re-arming the in-world load above. Once the picked slot has committed
        // (SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE=1, cleared when a new switch arms in
        // system_quit_repro_guards.rs), hold b78=-1: the loaded world can briefly drop to
        // world_up=false, and re-writing b78=slot then reloads in-world and bounces to title in a loop.
        // Any post-Continue write to GameMan+0xb78 enters the native requested-slot load branch (1.16.1
        // dump `FUN_14067b2f0`) and the 1.16.2 0x67141a crash path (runtime 6d7fdd89); do not use b78 as
        // a progress mechanism.
        unsafe { *((gm + GAME_MAN_REQUESTED_SLOT_B78_OFFSET) as *mut i32) = OWN_STEPPER_SLOT_NONE };
        // Clear the quit-save request flags during teardown (Ghidra + runtime; the `FUN_` names and
        // addresses below are the 1.16.1 dump's, except the advancer 0x140afbeb0).
        // The old world's MoveMapStep leaves its resident STEP_MoveMap(18) step only when the "ending
        // request" sub-machine (MoveMapStep.field25_0x12a, in the advancer 0x140afbeb0, ticked by the
        // MoveMap update
        // FUN_140aff730) walks case 0->..->7->8; case 8 calls FUN_140af9e80 to advance the parent step
        // (18->19->20->-1), which is what lets the InGameStep finish and the world tear down. The gate that
        // freezes it is case 7->8: it requires `ShouldSave() == false` and `FUN_140679460() == false`.
        // `ShouldSave` (0x1406794c0) = saveRequested(b72) && !CanShowSaveMenu() && menu_gate && bc4!=3;
        // `FUN_140679460` = GameMan+0xb73 && menu_gate && bc4!=3. Our return-title request set b72 and b73
        // (it intends a quit-save); the native quit clears them by saving, but we suppress the save (no save
        // on quit, by design), so they stay set -> ShouldSave/FUN_140679460 stay true -> case 7 hangs forever
        // -> child never finishes -> world never tears down = the "MOVE MAP 18/20" stall (runtime: the stuck
        // switch had b72=1 b73=1; the one that tore down had b72=0 b73=0). So clear both here every teardown
        // frame while the old world is up: this makes ShouldSave()/FUN_140679460() deterministically false,
        // unblocks the ending sub-machine, and is exactly the no-save-on-quit behavior we want (no disk
        // write; we are only dropping the request flags the game would otherwise satisfy via a save). Once
        // the world is gone (world_up=false) the block stops mattering; the post-commit dormancy latch and
        // continue_confirm own the incoming char's flags. GameMan+0xb73 is the byte right after b72.
        if world_up {
            unsafe {
                *((gm + GAME_MAN_SAVE_REQUESTED_B72_OFFSET) as *mut u8) = 0;
                *((gm + GAME_MAN_SAVE_REQUEST_COMPANION_B73_OFFSET) as *mut u8) = 0;
            }
            SYSTEM_QUIT_TEARDOWN_SAVEREQ_CLEAR_COUNT.fetch_add(1, Ordering::SeqCst);
        }
        // Do not repoint GameMan+0xac0 (set_save_slot) here: ac0 is a deserialize byproduct, never
        // read as load input, and writing it forges the `ac0==expected` evidence the Continue guard
        // relies on. The continue_confirm guard (system_quit_continue_confirm_hook) makes the picked
        // slot authoritative by driving a fresh feed-deserialize of it before the confirm streams.
        if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
            let requested_slot = unsafe { safe_read_i32(gm + GAME_MAN_REQUESTED_SLOT_B78_OFFSET) }
                .unwrap_or(OWN_STEPPER_SLOT_NONE);
            append_autoload_debug(format_args!(
                "system-quit-quickload: requested save-slot load index world_up={world_up} kept gm_b78=-1 (read_back={requested_slot}) selected_slot={slot} phase={} bc4=0x{return_title_job_predicate_bc4:x}",
                SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            ));
            // Save-gate diag during the stall (bc4=1): the quit-save orchestrator (1.16.1 dump
            // FUN_140afb970) skips the save unless force-latch 0x3d8c740 (1.16.2 0x3d856a0) == 0,
            // GameMan->save_state(+0xb80) == 0, and the menu gate (1.16.1 dump FUN_14080d660,
            // *(CSMenuMan[+0x80])->0x290==0 && ->0x298==0). Names the blocker while bc4 is frozen.
            // The globals are read through ENDING_REQUEST_FORCE_FLAG_RVA and CS_MENU_MAN_GLOBAL_RVA.
            //
            // An unread value is not a measured one: every read is an `Option`, and so is every
            // derived predicate, so a missing input renders as "unreadable" and names the field
            // instead of passing for `0` or manufacturing a blocker.
            let dsg_force = unsafe {
                safe_read_u8(er_game_base::mem::game_data_addr(
                    module_base,
                    ENDING_REQUEST_FORCE_FLAG_RVA,
                    "ENDING_REQUEST_FORCE_FLAG_RVA",
                ))
            };
            let dsg_ss = unsafe { safe_read_i32(gm + GAME_MAN_SAVE_STATE_B80_OFFSET) };
            let dsg_csm = unsafe {
                safe_read_usize(er_game_base::mem::game_data_addr(
                    module_base,
                    CS_MENU_MAN_GLOBAL_RVA,
                    "CS_MENU_MAN_GLOBAL_RVA",
                ))
            }
            .filter(|csm| *csm > 0x10000);
            let dsg_sub = dsg_csm
                .and_then(|csm| unsafe { safe_read_usize(csm + 0x80) })
                .filter(|sub| *sub > 0x10000);
            let dsg_m290 = dsg_sub.and_then(|sub| unsafe { safe_read_u8(sub + 0x290) });
            let dsg_m298 = dsg_sub.and_then(|sub| unsafe { safe_read_usize(sub + 0x298) });
            // `None` = at least one operand of the menu gate (1.16.1 dump FUN_14080d660) could not be
            // read. Not `false`:
            // "the menu gate is shut" and "we could not see the menu gate" are different facts
            // and only one of them is a blocker.
            let dsg_menu_ok = match (dsg_m290, dsg_m298) {
                (Some(m290), Some(m298)) => Some(m290 == 0 && m298 == 0),
                _ => None,
            };
            // The real orchestrator (1.16.1 dump FUN_140afb970, as are the names below) pump gate is bVar5:
            // bVar5 = ShouldSave() [saveRequested(b72) && !CanShowSaveMenu() && menu_gate && bc4!=3]
            //      || FUN_140679460() [b73 && menu_gate && bc4!=3]  ||  GetRequestedSaveSlotLoad()(b78) != -1.
            // If bVar5==0 the orchestrator returns without pumping bc4.
            let dsg_b72 = unsafe { safe_read_u8(gm + 0xb72) };
            let dsg_b73 = unsafe { safe_read_u8(gm + 0xb73) };
            let dsg_b78 = unsafe { safe_read_i32(gm + 0xb78) };
            let bc4_not3 = return_title_job_predicate_bc4 != 3;
            let dsg_should_save = match (dsg_b72, dsg_menu_ok) {
                (Some(b72), Some(menu_ok)) => Some(b72 != 0 && menu_ok && bc4_not3),
                _ => None,
            };
            let dsg_b73_save_pending = match (dsg_b73, dsg_menu_ok) {
                (Some(b73), Some(menu_ok)) => Some(b73 != 0 && menu_ok && bc4_not3),
                _ => None,
            };
            // A disjunction can be decided by a readable true even when a term is unreadable,
            // and only that shape is honest: `Some(true)` needs one true term, `Some(false)`
            // needs every term readable and false.
            let bvar5_est = {
                let terms = [dsg_should_save, dsg_b73_save_pending, dsg_b78.map(|b78| b78 != -1)];
                if terms.contains(&Some(true)) {
                    Some(true)
                } else if terms.iter().all(|term| *term == Some(false)) {
                    Some(false)
                } else {
                    None
                }
            };
            // The real bc4 blocker (deeper than bVar5; 1.16.1 dump names): the quit-save FUN_14067ba30
            // does the full
            // bc4-advancing save only if saveSlot < 10 and disableSaveMenu == 0; otherwise it falls
            // back to a plain save (FUN_14067b660) that writes disk but never advances bc4 (and
            // clears saveRequested). CanShowSaveMenu() == (CSMenuMan->disableSaveMenu != 0).
            let dsg_slot = unsafe {
                safe_read_i32(gm + core::mem::offset_of!(eldenring::cs::GameMan, save_slot))
            };
            let dsg_dsm = dsg_csm.and_then(|csm| unsafe {
                safe_read_u8(csm + CS_MENU_MAN_DISABLE_SAVE_MENU_OFFSET)
            });
            let pump_fallback = match (dsg_slot, dsg_dsm) {
                (Some(slot), Some(dsm)) => Some(!(0..=9).contains(&slot) || dsm != 0),
                // Same disjunction rule: an out-of-range slot decides it on its own.
                (Some(slot), None) if !(0..=9).contains(&slot) => Some(true),
                (None, Some(dsm)) if dsm != 0 => Some(true),
                _ => None,
            };
            /// Render an optional read for the log: the value when it was read, the word
            /// `unreadable` when it was not. Never a sentinel that can be mistaken for data.
            fn render<T: core::fmt::Display>(value: Option<T>) -> String {
                value.map_or_else(|| "unreadable".to_owned(), |value| value.to_string())
            }
            let dsg_blocker = if pump_fallback == Some(true) {
                "QUIT-SAVE FALLBACK(saveSlot>=10 or disableSaveMenu!=0 -> plain save, bc4 NOT advanced)"
            } else if dsg_force == Some(0)
                && dsg_ss == Some(0)
                && dsg_menu_ok == Some(true)
                && bvar5_est == Some(true)
                && pump_fallback == Some(false)
            {
                "NONE(every gate READ and passing, but bc4 stuck -- recheck the orchestrator)"
            } else if dsg_force.is_none()
                || dsg_ss.is_none()
                || dsg_menu_ok.is_none()
                || pump_fallback.is_none()
                || bvar5_est.is_none()
            {
                // The honest answer whenever any operand is missing: this diag has not found a
                // blocker, and must not name one. Which field is absent is in the line itself.
                "UNREADABLE(one or more gate inputs could not be read -- NO blocker determined)"
            } else if dsg_force != Some(0) {
                "FORCE_LATCH(0x143d8c740)"
            } else if dsg_ss != Some(0) {
                "save_state"
            } else if dsg_menu_ok != Some(true) {
                "MENU_GATE(ProfileSelect)"
            } else {
                "bVar5=0(no save cond: b72/b73 off AND b78==-1 -- b78 likely OUR guard starving the pump)"
            };
            append_autoload_debug(format_args!(
                "save-gate-diag(stall): force={} save_state={} bc4=0x{return_title_job_predicate_bc4:x} menu_gate_ok={} b72={} b73={} b78={} bVar5_est={} saveSlot={} disableSaveMenu={} pump_fallback={} -> blocked_by={dsg_blocker}",
                render(dsg_force.map(|force| format!("0x{force:x}"))),
                render(dsg_ss),
                render(dsg_menu_ok),
                render(dsg_b72),
                render(dsg_b73),
                render(dsg_b78),
                render(bvar5_est),
                render(dsg_slot),
                render(dsg_dsm),
                render(pump_fallback),
            ));
            // Case-7 7->8 gate, computed from the decompiled formulas (advancer case 7; the `FUN_`
            // names here are the 1.16.1 dump's). Advance needs all of: c1 FUN_14067a170[saveState
            // b80==0], c2 !ShouldSave, c3 !FUN_140679460, c4 FUN_140a9ceb0(CSRemo) [so far always
            // passing]. ShouldSave = b72 && !CanShowSaveMenu() && menu_gate && bc4!=3, and
            // !CanShowSaveMenu()==(disableSaveMenu==0). Every condition is an `Option`.
            let bc4_not3_c = return_title_job_predicate_bc4 != 3;
            let c1_savestate0 = dsg_ss.map(|save_state| save_state == 0);
            let shouldsave = match (dsg_b72, dsg_dsm, dsg_menu_ok) {
                (Some(b72), Some(dsm), Some(menu_ok)) => {
                    Some(b72 != 0 && dsm == 0 && menu_ok && bc4_not3_c)
                }
                // A conjunction is false as soon as one readable term is false, however many
                // others are missing -- the mirror of the disjunction rule above.
                (Some(0), _, _) | (_, _, Some(false)) => Some(false),
                _ if !bc4_not3_c => Some(false),
                _ => None,
            };
            let b73_save_pending = match (dsg_b73, dsg_menu_ok) {
                (Some(b73), Some(menu_ok)) => Some(b73 != 0 && menu_ok && bc4_not3_c),
                (Some(0), _) | (_, Some(false)) => Some(false),
                _ if !bc4_not3_c => Some(false),
                _ => None,
            };
            let c2_not_shouldsave = shouldsave.map(|value| !value);
            let c3_not_b73_save_pending = b73_save_pending.map(|value| !value);
            let case7_blocker = if c1_savestate0 == Some(false) {
                "C1 saveState(b80)!=0"
            } else if c2_not_shouldsave == Some(false) {
                "C2 ShouldSave==true (unexpected: saving-disabled should force it false)"
            } else if c3_not_b73_save_pending == Some(false) {
                "C3 b73_save_pending==true (b73 && menu_gate && bc4!=3)"
            } else if c1_savestate0.is_none()
                || c2_not_shouldsave.is_none()
                || c3_not_b73_save_pending.is_none()
            {
                "UNREADABLE(a case-7 condition's input could not be read -- NO verdict)"
            } else {
                "C1-3 pass -> C4 CSRemo (1.16.1 dump FUN_140a9ceb0) or advancer not ticking"
            };
            append_autoload_debug(format_args!(
                "case7-gate(4-bool): c1_savestate0={} c2_not_shouldsave={}(shouldsave={}) c3_not_b73_save_pending={}(b73_save_pending={}) [b80={} b72={} b73={} disableSaveMenu={} menu_gate_ok={} bc4!=3={bc4_not3_c}] -> case7_blocker={case7_blocker}",
                render(c1_savestate0),
                render(c2_not_shouldsave),
                render(shouldsave),
                render(c3_not_b73_save_pending),
                render(b73_save_pending),
                render(dsg_ss),
                render(dsg_b72),
                render(dsg_b73),
                render(dsg_dsm),
                render(dsg_menu_ok),
            ));
        }
    }
    let post_continue_handoff_active = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        >= SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
        && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst) != 0;
    if post_continue_handoff_active
        && SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.load(Ordering::SeqCst) > 0
        && return_title_job_predicate_bc4 == GAME_MAN_RETURN_TITLE_JOB_PREDICATE_READY
        && tick % OWN_STEPPER_LOG_INTERVAL == null as u64
    {
        append_autoload_debug(format_args!(
            "system-quit-quickload: suppressing return-title final-functor retry during post-Continue SetState5/MoveMap handoff (bc4=0x{return_title_job_predicate_bc4:x}); reload stream owns the session until phase IDLE"
        ));
    }
    if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        >= SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN
        && !post_continue_handoff_active
        && SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.load(Ordering::SeqCst) > 0
        && return_title_job_predicate_bc4 == GAME_MAN_RETURN_TITLE_JOB_PREDICATE_READY
        && SYSTEM_QUIT_RETURN_TITLE_FINAL_FUNCTOR_CALL_COUNT
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    {
        // The return-title save has finished writing the active slot into the active file (bc4 is
        // terminal only after save_state returned to 0). Re-commit the foreign candidate now so a
        // same-slot switch's fresh deserialize reads the picked character instead of the clobbered
        // active one (see system_quit_save_swap_recommit_after_return_title_save).
        system_quit_save_swap_recommit_after_return_title_save();
        let system_dialog = SYSTEM_QUIT_QUICKLOAD_RETURN_CHAIN_SYSTEM_DIALOG.load(Ordering::SeqCst);
        let queue = if system_dialog != 0 && system_dialog != TITLE_OWNER_SCAN_START_ADDRESS {
            system_dialog + 0x10
        } else {
            TITLE_OWNER_SCAN_START_ADDRESS
        };
        let queue_ready = if queue != TITLE_OWNER_SCAN_START_ADDRESS {
            match game_rva(MENU_JOB_QUEUE_READY_RVA) {
                Ok(ready_addr) => {
                    let ready: unsafe extern "system" fn(usize) -> u8 =
                        unsafe { std::mem::transmute(ready_addr) };
                    unsafe { ready(queue) != 0 }
                }
                Err(_) => false,
            }
        } else {
            false
        };
        match (
            game_rva(SYSTEM_QUIT_RETURN_TITLE_FINAL_JOB_BUILDER_RVA),
            game_rva(MENU_JOB_SUBMIT_RVA),
            queue_ready,
        ) {
            (Ok(builder_addr), Ok(submit_addr), true) => {
                let builder: unsafe extern "system" fn(usize) -> usize =
                    unsafe { std::mem::transmute(builder_addr) };
                let submit: unsafe extern "system" fn(usize, usize) =
                    unsafe { std::mem::transmute(submit_addr) };
                let mut job_slot: usize = 0;
                let job_slot_ptr = (&raw mut job_slot) as usize;
                unsafe { builder(job_slot_ptr) };
                append_autoload_debug(format_args!(
                    "system-quit-quickload: native return-title predicate terminal bc4=0x{return_title_job_predicate_bc4:x}; submitting queued final-functor job builder=0x{builder_addr:x} submit=0x{submit_addr:x} system_dialog=0x{system_dialog:x} queue=0x{queue:x} job=0x{job_slot:x} after suppressed Decision UI"
                ));
                if job_slot != 0 && job_slot != TITLE_OWNER_SCAN_START_ADDRESS {
                    unsafe { submit(queue, job_slot_ptr) };
                } else {
                    SYSTEM_QUIT_RETURN_TITLE_FINAL_FUNCTOR_CALL_COUNT.store(0, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "system-quit-quickload: final-functor job builder produced no plausible job builder=0x{builder_addr:x} job=0x{job_slot:x}"
                    ));
                }
            }
            (builder_result, submit_result, ready) => {
                SYSTEM_QUIT_RETURN_TITLE_FINAL_FUNCTOR_CALL_COUNT.store(0, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "system-quit-quickload: final-functor queued submit deferred at bc4=0x{return_title_job_predicate_bc4:x} builder_ok={} submit_ok={} queue_ready={ready} system_dialog=0x{system_dialog:x} queue=0x{queue:x}",
                    builder_result.is_ok(),
                    submit_result.is_ok()
                ));
            }
        }
    }
    if phase == OWN_STEPPER_PHASE_S2_INVOKE
        || phase == OWN_STEPPER_PHASE_S2_ACTIVATE
        || phase == OWN_STEPPER_PHASE_S2_MOUNT_POLL
        || phase == OWN_STEPPER_PHASE_S2_CONFIRM
    {
        unsafe { own_stepper_stage2(owner, module_base, gm, slot, tick, null) };
        return true;
    }
    if phase == OWN_STEPPER_PHASE_MENU
        && FULLREAD_PHASE.load(Ordering::SeqCst) == FULLREAD_PHASE_GUARD
    {
        // Direct-file save sources own FULLREAD_PHASE via the native full-read chain (which reads the
        // staged save itself); let it run its own GUARD/COMMIT, not the Continue-item guard below.
        // This covers both the missing-save picker and explicit loose `save_file` config.
        // `direct_save_file_source_active()` says where the bytes come from, not whether the native
        // Continue row can be used, so the route decides.
        if (direct_save_file_source_active() && direct_source_runs_title_full_read())
            || unsafe { boot_default_needs_full_read(owner, module_base) }
        {
            unsafe { native_fullread_tick(owner, module_base, tick) };
            return true;
        }
        // Native Continue can reset title-menu visual latches while its modal-confirm branch waits.
        // The product intent is to disable that confirm wait after the native load has produced
        // loaded-slot evidence, so keep the post-submit guard running instead of re-gating on title
        // visuals that are no longer authoritative.
        let guard_ready = ProductCoreAutoloadReady {
            committed: TITLE_STATE_OWNER_GONE,
            requested: TITLE_STATE_OWNER_GONE,
            table: null,
            session: null,
            game_data_man: null,
            profile_summary: null,
            iodev: null,
            heap_allocator: null,
            title_dialog: null,
            title_in_loop: false,
            title_in_textfadeout: false,
            menu_opened_latch: null,
            press_start_proxy: null,
            press_start_context: null,
        };
        unsafe { product_continue_autoload_tick(owner, module_base, gm, slot, tick, &guard_ready) };
        return true;
    }
    // Menu-free switch reload. The genuine System->Quit->Load-Profile switch tears the old world down cleanly (ending-request
    // recovery), but the warm-rebuilt TitleTopDialog never reaches Loop (press-start SceneObjProxy at
    // dialog+0xb78 unbound post-return-title), so product_core_autoload_ready below returns None forever
    // and the native accept-byte/open-menu path deadlocks; native_fullread_tick also stands down for a
    // switch and its direct-file call sites are inactive on the default save. Drive the picked slot
    // through the menu-free native-ownership commit (same final SetState5 as the boot load, fed from our
    // own disk bytes). Fires only for a genuine in-world switch at a clean title, never the boot autoload
    // or the spurious boot self-reload -- four independent discriminators, any one of which excludes boot:
    //   * QUICKLOAD_PHASE >= RETURN_TITLE_REQUESTED  -- a switch is in progress (boot=idle)
    //   * ARM_PLAYER_WAS_ABSENT == 0                 -- Genuine switch (armed in-world), not the spurious
    //                                                   boot self-reload (armed while player absent -> 1)
    //   * player absent now                          -- old world torn down (clean title): makes the
    //                                                   gaitem reset safe, never deser into a live world
    //   * picked slot in 0..TITLE_PROFILE_SLOT_COUNT -- a real profile slot (boot=usize::MAX)
    //   * FRESH_DESER_DONE == 0                      -- not already committed this switch
    let picked = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
    if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
        && SYSTEM_QUIT_ARM_PLAYER_WAS_ABSENT.load(Ordering::SeqCst) == 0
        && picked < TITLE_PROFILE_SLOT_COUNT
        && gm != null
        && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 0
        && unsafe { PlayerIns::local_player_mut() }.is_err()
        // Clean-A/B: skip the menu-free switch-reload so the harness's menu-driven Continue is the sole
        // reload path -- isolates menu-free vs menu-driven under identical epoch1 (bd STEP4-runtime-trace).
        && !crate::compat::gating::switch_reload_ownload_disabled()
        && unsafe {
            crate::compat::own_load::own_load_switch_reload_fire(
                module_base,
                gm,
                owner,
                picked as i32,
                tick,
            )
        }
    {
        return true;
    }
    let Some(ready) = (unsafe { product_core_autoload_ready(owner, module_base, gm, slot) }) else {
        let committed = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }
            .unwrap_or(TITLE_STATE_OWNER_GONE);
        let requested = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_OFFSET) }
            .unwrap_or(TITLE_STATE_OWNER_GONE);
        let table =
            unsafe { safe_read_usize(owner + TITLE_OWNER_INSTANCE_TABLE_OFFSET) }.unwrap_or(null);
        let session = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                module_base,
                BEGIN_LOGO_SESSION_SINGLETON_RVA,
                "BEGIN_LOGO_SESSION_SINGLETON_RVA",
            ))
        }
        .unwrap_or(null);
        let game_data_man = game_data_man_ptr_or_null();
        let profile_summary = if game_data_man != null {
            unsafe { safe_read_usize(game_data_man + SLOT_MANAGER_CONTAINER_OFFSET) }
                .unwrap_or(null)
        } else {
            null
        };
        let iodev = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                module_base,
                IODEV_GLOBAL_RVA,
                "IODEV_GLOBAL_RVA",
            ))
        }
        .unwrap_or(null);
        let heap_allocator = crate::runtime_heap_allocator_ptr_or_null();
        let dialog =
            unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(null);
        let dialog_vt = if dialog != null {
            unsafe { safe_read_usize(dialog) }.unwrap_or(null)
        } else {
            null
        };
        let press_start_proxy = dialog + TITLE_PRESS_START_SCENE_PROXY_B78_OFFSET;
        let press_start_vt = if dialog != null {
            unsafe { safe_read_usize(press_start_proxy) }.unwrap_or(null)
        } else {
            null
        };
        // Both expected vtables resolved once, and neither may be zero. `press_start_vt` and
        // `dialog_vt` are both `unwrap_or(null)` where `null` is `usize::MIN` = 0, which is also
        // what `game_data_addr` answers for a refusal -- so `0 == 0` would read a press-start
        // context out of an object with no vtable and take the title's loop/fadeout state off a
        // dialog nothing had identified.
        let want_scene_obj_proxy_vt = er_game_base::mem::game_data_addr(
            module_base,
            SCENE_OBJ_PROXY_VTABLE_RVA,
            "SCENE_OBJ_PROXY_VTABLE_RVA",
        );
        let want_title_dialog_vt = er_game_base::mem::game_data_addr(
            module_base,
            TITLE_TOP_DIALOG_VTABLE_RVA,
            "TITLE_TOP_DIALOG_VTABLE_RVA",
        );
        let press_start_vt_is_scene_obj_proxy =
            want_scene_obj_proxy_vt != null && press_start_vt == want_scene_obj_proxy_vt;
        let press_start_context = if press_start_vt_is_scene_obj_proxy {
            unsafe { safe_read_usize(press_start_proxy + SCENE_OBJ_PROXY_CONTEXT_20_OFFSET) }
                .unwrap_or(null)
        } else {
            null
        };
        let (title_loop, title_textfadeout, menu_opened_latch) =
            if want_title_dialog_vt != null && dialog_vt == want_title_dialog_vt {
                let state = unsafe { title_dialog_state(dialog, module_base) };
                (state.in_loop, state.in_textfadeout, state.menu_opened_latch)
            } else {
                (false, false, null)
            };
        PRODUCT_CORE_LAST_TITLE_DIALOG.store(dialog, Ordering::SeqCst);
        PRODUCT_CORE_LAST_TITLE_DIALOG_VT.store(dialog_vt, Ordering::SeqCst);
        PRODUCT_CORE_LAST_TITLE_IN_LOOP.store(title_loop as usize, Ordering::SeqCst);
        PRODUCT_CORE_LAST_TITLE_IN_TEXTFADEOUT.store(title_textfadeout as usize, Ordering::SeqCst);
        PRODUCT_CORE_LAST_MENU_OPENED_LATCH.store(menu_opened_latch, Ordering::SeqCst);
        PRODUCT_CORE_LAST_PRESS_START_PROXY.store(press_start_proxy, Ordering::SeqCst);
        PRODUCT_CORE_LAST_PRESS_START_VT.store(press_start_vt, Ordering::SeqCst);
        PRODUCT_CORE_LAST_PRESS_START_CONTEXT.store(press_start_context, Ordering::SeqCst);
        let blocker =
            if committed != TITLE_STEP_MENU_JOB_WAIT || requested != TITLE_STEP_MENU_JOB_WAIT {
                PRODUCT_CORE_BLOCKER_TITLE_OWNER_STATE
            } else if table
                != er_game_base::mem::game_data_addr(
                    module_base,
                    INNER_TITLE_STATE_TABLE_RVA,
                    "INNER_TITLE_STATE_TABLE_RVA",
                )
            {
                PRODUCT_CORE_BLOCKER_TITLE_TABLE
            } else if session == null {
                PRODUCT_CORE_BLOCKER_SESSION
            } else if game_data_man == null {
                PRODUCT_CORE_BLOCKER_GAME_DATA_MAN
            } else if profile_summary == null {
                PRODUCT_CORE_BLOCKER_PROFILE_SUMMARY
            } else if iodev == null {
                PRODUCT_CORE_BLOCKER_IODEV
            } else if heap_allocator == null {
                PRODUCT_CORE_BLOCKER_HEAP_ALLOCATOR
            } else if want_title_dialog_vt == null || dialog_vt != want_title_dialog_vt {
                PRODUCT_CORE_BLOCKER_TITLE_DIALOG
            // Resolved, reusing the value the press-start context read above already screened:
            // `CS::SceneObjProxy`'s vtable moves between builds (1.16.2 0x2a94a70, 2.7.2.0
            // 0x2a99be0), and a stale value reports `BLOCKER_PRESS_START` forever.
            } else if !press_start_vt_is_scene_obj_proxy || press_start_context == null {
                PRODUCT_CORE_BLOCKER_PRESS_START
            } else if !title_loop
                && !title_textfadeout
                && menu_opened_latch == OWN_STEPPER_MENU_OPENED_NO
            {
                PRODUCT_CORE_BLOCKER_TITLE_STATE
            } else {
                PRODUCT_CORE_BLOCKER_UNKNOWN
            };
        PRODUCT_CORE_READY_BLOCKS.fetch_add(1, Ordering::SeqCst);
        PRODUCT_CORE_LAST_BLOCKER.store(blocker, Ordering::SeqCst);
        // Log the moment the outstanding term changes; the interval sample below is too coarse to
        // name which of the eleven terms held the autoload up.
        let previously_logged = PRODUCT_CORE_LOGGED_BLOCKER.swap(blocker, Ordering::SeqCst);
        if previously_logged != blocker {
            append_autoload_debug(format_args!(
                "product-core-autoload: readiness blocker {previously_logged} -> {blocker} at tick={tick} (blocker ids: 3 title-owner-state, 4 title-table, 5 session, 6 game-data-man, 7 profile-summary, 8 iodev, 9 heap, 10 title-dialog, 11 press-start, 12 title-state, 13 unknown)"
            ));
        }
        if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
            append_autoload_debug(format_args!(
                "product-core-autoload: waiting for core readiness owner=0x{owner:x} state={committed}/{requested} table=0x{table:x} session=0x{session:x} gm=0x{gm:x} return_title_bc4=0x{return_title_job_predicate_bc4:x} gdm=0x{game_data_man:x} profile=0x{profile_summary:x} iodev=0x{iodev:x} heap=0x{heap_allocator:x} title_loop={title_loop} title_textfadeout={title_textfadeout} menu_latch={menu_opened_latch} press_start_proxy=0x{press_start_proxy:x} press_start_vt=0x{press_start_vt:x} press_start_ctx=0x{press_start_context:x} slot={slot} tick={tick}"
            ));
        }
        return true;
    };
    PRODUCT_CORE_LAST_TITLE_DIALOG.store(ready.title_dialog, Ordering::SeqCst);
    PRODUCT_CORE_LAST_TITLE_DIALOG_VT.store(
        unsafe { safe_read_usize(ready.title_dialog) }.unwrap_or(null),
        Ordering::SeqCst,
    );
    PRODUCT_CORE_LAST_TITLE_IN_LOOP.store(ready.title_in_loop as usize, Ordering::SeqCst);
    PRODUCT_CORE_LAST_TITLE_IN_TEXTFADEOUT
        .store(ready.title_in_textfadeout as usize, Ordering::SeqCst);
    PRODUCT_CORE_LAST_MENU_OPENED_LATCH.store(ready.menu_opened_latch, Ordering::SeqCst);
    PRODUCT_CORE_LAST_PRESS_START_PROXY.store(ready.press_start_proxy, Ordering::SeqCst);
    PRODUCT_CORE_LAST_PRESS_START_VT.store(
        unsafe { safe_read_usize(ready.press_start_proxy) }.unwrap_or(null),
        Ordering::SeqCst,
    );
    PRODUCT_CORE_LAST_PRESS_START_CONTEXT.store(ready.press_start_context, Ordering::SeqCst);
    PRODUCT_CORE_READY_SUCCESSES.fetch_add(1, Ordering::SeqCst);
    PRODUCT_CORE_LAST_BLOCKER.store(PRODUCT_CORE_BLOCKER_READY, Ordering::SeqCst);
    if phase == OWN_STEPPER_PHASE_MENU {
        // Deliver the product accept latch in the same TitleTopDialog::update frame that consumes
        // it. The game-task write can be cleared by other menu handlers before update reaches its
        // tail, leaving a40 at zero indefinitely despite a core-ready title.
        unsafe { install_title_update_hook(module_base) };
        unsafe { maybe_hide_title_press_start(module_base, &ready) };
        unsafe { maybe_hide_title_logo_surface(module_base, &ready) };
        // `TitleTopDialog::open_menu` sets a40 only while it assembles and drains its
        // native job chain.  The follow-up update returns to a40==0 even though the
        // menu transition was accepted.  Re-arming the accept byte then restarts that
        // transition forever and starves the semantic Continue row.  Once the
        // one-way own latch observed the native a40 edge, wait for that row instead.
        if ready.menu_opened_latch == OWN_STEPPER_MENU_OPENED_NO
            && OWN_STEPPER_MENU_OPENED.load(Ordering::SeqCst) == OWN_STEPPER_MENU_OPENED_NO
        {
            unsafe { maybe_refresh_title_profile_cover(module_base, &ready) };
            // Main-branch preservation: do NOT call TitleTopDialog::open_menu from this game-task
            // context. Static disasm of TitleTopDialog::update shows the natural path only calls
            // open_menu from inside the live update frame after the accept gate, then immediately
            // drains the MenuWindow job pump at the tail of the same function. Direct game-task
            // open_menu set a40 but left only the idle Continue candidate observable. Use the decoded
            // zero-input accept byte lever instead and wait for the native update frame to build/drain
            // the real Continue row.
            unsafe { maybe_set_title_accept_byte(module_base) };
            if !TITLE_ACCEPT_BYTE_GATE_FIRED.load(Ordering::SeqCst) {
                if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
                    append_autoload_debug(format_args!(
                        "product-core-autoload: waiting to arm native title accept byte dialog=0x{:x} loop={} textfadeout={} latch={} slot={slot} tick={tick}",
                        ready.title_dialog,
                        ready.title_in_loop,
                        ready.title_in_textfadeout,
                        ready.menu_opened_latch
                    ));
                }
                return true;
            }
            if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
                append_autoload_debug(format_args!(
                    "product-core-autoload: PRESS BUTTON component ready; armed/retried native title accept byte for in-update open-menu/drain (dialog=0x{:x} press_start_proxy=0x{:x}) -- waiting for native a40/menu-open latch before declaring menu opened",
                    ready.title_dialog, ready.press_start_proxy
                ));
            }
            return true;
        }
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
                "product-core-autoload: native title menu-open latch observed (a40={}) after accept-byte arm; Continue rows may now be driven",
                ready.menu_opened_latch
            ));
        }
        // After menu-open (a40==1): commit the load. Default = the proven native Continue char-load
        // (the unchanged block below). The default-off ProfileSelect load flow instead fires the
        // Load-Game row to open a live ProfileLoadDialog (the render context in which the profile
        // renderer's per-slot refresh gate is satisfied), holds for the portrait render, then drives
        // the same STAGE2 commit. `profile_select_load_flow_enabled()` is a compile-time const, so
        // when off this branch is dead-code-eliminated and execution falls through to the unchanged
        // Continue path below (byte-identical).
        if profile_select_load_flow_enabled() {
            unsafe { product_profile_select_load_flow(owner, module_base, slot, tick) };
            return true;
        }
        // Force live profile render (diagnostic, default-off): at the open main menu kick the live
        // character-model build + capture the rendered gx so the now-loading forge can display the
        // real head. One-shot; the build takes ~133ms (run 130619) and the teardown-spare hook keeps
        // the gx alive across Continue. No hold: if the build loses the race the capture never fires.
        if force_profile_render_enabled() {
            unsafe { force_profile_render_tick(module_base, slot) };
        }
        if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            >= SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN
            && gm != null
            && slot >= OWN_STEPPER_SLOT_ZERO
        {
            let requested_slot = unsafe { safe_read_i32(gm + GAME_MAN_REQUESTED_SLOT_B78_OFFSET) }
                .unwrap_or(OWN_STEPPER_SLOT_NONE);
            if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
                append_autoload_debug(format_args!(
                    "system-quit-quickload: leaving requested save-slot load index untouched before Continue selected_slot={slot} gm_b78={requested_slot} -- SetState5 handoff owns reload; phase-4 task must not re-arm b78"
                ));
            }
        }
        // Switch safety: for the in-world System->Quit->Load-Profile switch, do not drive any native
        // Continue/menu-readiness probing or the autoload tick until the old world is actually torn
        // down (local player absent). Those calls poke native menu/Scaleform functions from the game
        // task; running them while the old world + menu pump are live races the pump and corrupts
        // Scaleform (non-deterministic execute-fault). The menu-pump-owned chain (native confirm
        // Success pops ProfileSelect -> Run-hook submits the return-title chain -> world teardown)
        // must complete first; once the player goes absent this drives the load at a clean title,
        // exactly like the boot autoload. Boot has no System-Quit phase, and at a fresh title there is
        // no local player, so this passes immediately there.
        let current_switch_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
        if current_switch_phase != SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE
            && unsafe { PlayerIns::local_player_mut() }.is_ok()
        {
            if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
                append_autoload_debug(format_args!(
                    "product-core-autoload: SWITCH holding native Continue driving until old world torn down -- local player still present slot={slot} tick={tick}"
                ));
            }
            return true;
        }
        if current_switch_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
            && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst) != 0
        {
            if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
                append_autoload_debug(format_args!(
                    "product-core-autoload: SWITCH post-Continue handoff waiting for phase-IDLE stable-world proof -- phase={current_switch_phase} slot={slot}; not driving another Continue"
                ));
            }
            return true;
        }
        if !unsafe { product_continue_action_ready(&ready, module_base, gm, slot) } {
            if tick % OWN_STEPPER_LOG_INTERVAL == null as u64 {
                append_autoload_debug(format_args!(
                    "product-core-autoload: waiting for native Continue action readiness owner=0x{owner:x} state={}/{} dialog=0x{:x} menu_latch={} press_start_proxy=0x{:x} slot={slot} -- no direct_build/input fallback",
                    ready.committed,
                    ready.requested,
                    ready.title_dialog,
                    ready.menu_opened_latch,
                    ready.press_start_proxy
                ));
            }
            return true;
        }
        if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
            >= SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN
        {
            SYSTEM_QUIT_QUICKLOAD_PHASE.store(
                SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF,
                Ordering::SeqCst,
            );
            SYSTEM_QUIT_QUICKLOAD_AUTOLOAD_HANDOFF_COUNT.fetch_add(1, Ordering::SeqCst);
            // install_system_quit_gaitem_{finalize,lookup,deserialize}_hook have no callers.
        }
        // Direct-file save source: the "native Continue row" product_continue waits for can be stale
        // or backed by an empty ProfileSummary. Picker path already used this bypass; explicit loose
        // `save_file` needs the same verified native full-read chain. It marks the slot occupied (so
        // the save-load gate 0x14067c500 accepts it), reads the staged save itself
        // (submit/drain/deserialize), and commits (continue_confirm -> SetState5) into the redirected
        // staged save. The user's original source save remains read-only.
        //
        // A picked save takes this bypass only while its slot has no readable `CS::ProfileSummary`
        // record; once the summary re-read lands it takes the native Continue path, which
        // deserializes in-world from `CS::MoveMapStep::DoSaveStuff`, the only caller `0x14067c590`
        // has. See `crate::autoload_route`.
        if (direct_save_file_source_active() && direct_source_runs_title_full_read())
            || unsafe { boot_default_needs_full_read(owner, module_base) }
        {
            unsafe { native_fullread_tick(owner, module_base, tick) };
            return true;
        }
        unsafe { product_continue_autoload_tick(owner, module_base, gm, slot, tick, &ready) };
    }
    let phase_now = OWN_STEPPER_PHASE.load(Ordering::SeqCst);
    if phase_now == OWN_STEPPER_PHASE_S2_INVOKE
        || phase_now == OWN_STEPPER_PHASE_S2_ACTIVATE
        || phase_now == OWN_STEPPER_PHASE_S2_MOUNT_POLL
        || phase_now == OWN_STEPPER_PHASE_S2_CONFIRM
    {
        unsafe { own_stepper_stage2(owner, module_base, gm, slot, tick, null) };
    }
    true
}
