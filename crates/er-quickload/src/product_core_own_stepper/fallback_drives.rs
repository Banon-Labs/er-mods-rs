// The RE notes in this macro cite 1.16.2 addresses (the build the RE was done on). The code
// resolves only named `_RVA` constants, which are 2.7.2.0 rvas.
macro_rules! own_stepper_idx10_fallbacks {
    ($owner:ident, $framectx:ident, $n:ident, $base:ident, $phase:ident, $gm:ident, $c30:ident, $b80:ident, $want_slot:ident, $pass_through:ident) => {{
        // `format_args!` implicit captures resolve at this macro's definition site.
        let owner = $owner;
        let n = $n;
        let gm = $gm;
        let c30 = $c30;
        let b80 = $b80;
        let want_slot = $want_slot;
    // native_continue: the load fires through the press-any-button advance and the title accept
    // byte (2026-06-24), so this only runs the save-not-loaded watchdog and world-stream telemetry,
    // then passes through.
    if native_continue_enabled() {
        unsafe { save_load_watchdog() };
        unsafe { own_load_stream_telemetry($base, $gm, $owner, n) };
        $pass_through(false);
        return;
    }
    // `read_global_ptr`, not a raw `base + RVA` read: `.data` globals move between builds; it
    // resolves for the running build and answers 0 on a refusal, unmapped page or null global.
    let read_iodev = || {
        let iodev = er_game_base::mem::read_global_ptr($base, IODEV_GLOBAL_RVA, "IODEV_GLOBAL_RVA");
        if iodev != TITLE_OWNER_SCAN_START_ADDRESS {
            unsafe {
                (
                    *((iodev + IODEV_INFLIGHT_10_OFFSET) as *const usize),
                    *((iodev + IODEV_REQHANDLE_18_OFFSET) as *const usize),
                    *((iodev + IODEV_REQHANDLE_20_OFFSET) as *const usize),
                )
            }
        } else {
            (
                TITLE_OWNER_SCAN_START_ADDRESS,
                TITLE_OWNER_SCAN_START_ADDRESS,
                TITLE_OWNER_SCAN_START_ADDRESS,
            )
        }
    };
    // Verify-only own-load and cold char-mount experiments bypass the menu drive (see
    // `own_load_enabled` / `cold_char_mount_enabled`); pass-through keeps the title ticking.
    if own_load_enabled() && unsafe { title_boot_ready($owner, $base) } {
        unsafe { own_load_drive($base, $gm, $owner, $want_slot, n) };
        // Every own_load frame, through the loading screen: is the stream advancing or frozen.
        unsafe { own_load_stream_telemetry($base, $gm, $owner, n) };
        $pass_through(false);
        return;
    }
    if cold_char_mount_enabled() && unsafe { title_boot_ready($owner, $base) } {
        unsafe { cold_char_mount_drive($base, $gm, $want_slot, n) };
        $pass_through(false);
        return;
    }
    if $phase == OWN_STEPPER_PHASE_MENU {
        // $want_slot == -1 means "most recent" (resolved at PHASE_S2_ACTIVATE), not "do nothing".
        if !unsafe { title_boot_ready($owner, $base) } {
            if n % OWN_STEPPER_LOG_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS as u64 {
                append_autoload_debug(format_args!(
                    "own_stepper: waiting for title_boot_ready before menu drive #{n} owner=0x{owner:x}"
                ));
            }
            $pass_through(false);
            return;
        }
        if let StartupModalBlockingState::Blocking {
            dialog,
            vtable,
            closing_latch,
        } = startup_modal_blocking_state()
        {
            if n % OWN_STEPPER_LOG_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS as u64 {
                append_autoload_debug(format_args!(
                    "own_stepper: startup_modal_blocking_state=Blocking dialog=0x{dialog:x} vt=0x{vtable:x} closing_latch={closing_latch} before menu drive #{n}"
                ));
            }
            $pass_through(false);
            return;
        }
        // No SetState(5) here: GameMan+0xb80 reaches 3 only when the native MoveMapListStep async
        // job pumps the menu deserialize 0x14082d6e0. Hand-driven b80 levers all fail: disp2
        // 0x140afd060's b78 route is gated by the title-accept latch [0x143d8c740], and FD4
        // stream-worker registration (1.16.2 0x140af1b40, task 0x144842d40, key 0x59682f01) alone
        // does not advance it; PlayGame then defaults to a null new-game character (which
        // autosaved over the live slot once). So build the main menu and drive its Load-Game entry.
        //
        // Stage 1: the parked press-any-button title is the first state 10, before BeginTitle, so
        // $owner+0x138 holds only intro items. Walk the bare tree (verifies the live FD4 SBO vector
        // layout), then SetState to build the main menu; PHASE_MENU_BUILD finds the Load-Game leaf.
        // T0 starts the timeline (the first timeline_event sets the epoch).
        timeline_event(
            "T0",
            n,
            format_args!("owner=0x{owner:x} state10 slot={want_slot} c30=0x{c30:x}"),
        );
        let (bare, bare_tree) = (
                unsafe { diagnostic_menu_walk($owner, $base, "bare", true) },
                unsafe {
                    diagnostic_job_tree_walk(
                        $owner,
                        $base,
                        TITLE_OWNER_MENU_HOLDER_E0_OFFSET,
                        "bare-tree",
                        true,
                    )
                },
        );
        // Stage 1c: replicate the native press handler (1.16.2 0x140b0b6b0): SetState($owner,
        // 2=BeginLogo); the pump advances 2->3->10 and builds Continue / Load-Game (d180) / New-Game
        // into the CSMenu registry at $owner+0xe0, whose update 0x1409ac260 ticks each entry.
        // BeginTitle(3) alone built only the BackScreen. BeginLogo hard-asserts the session
        // singleton 0x14458ff38, so fall back to BeginTitle while it is null. No save write.
        let session = unsafe { safe_read_usize(er_game_base::mem::game_data_addr($base, BEGIN_LOGO_SESSION_SINGLETON_RVA, "BEGIN_LOGO_SESSION_SINGLETON_RVA")) }
            .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
        let target_state = if session != TITLE_OWNER_SCAN_START_ADDRESS {
            TITLE_STEP_BEGIN_LOGO
        } else {
            TITLE_STEP_BEGIN_TITLE
        };
        // STEP_BeginLogo builds the main-menu list via (1.16.2) 0x14081f180 only when
        // [$owner+0xb8]==0; otherwise it skips to SetState(3) without the build. Clear it.
        let beginlogo_gate =
            unsafe { safe_read_usize($owner + TITLE_OWNER_BEGINLOGO_LIST_GATE_B8_OFFSET) }
                .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
        if target_state == TITLE_STEP_BEGIN_LOGO {
            unsafe {
                *(($owner + TITLE_OWNER_BEGINLOGO_LIST_GATE_B8_OFFSET) as *mut u32) =
                    TITLE_OWNER_BEGINLOGO_GATE_CLEAR;
            }
        }
        // `game_data_addr` answers 0 on any build but 2.7.2.0; calling that would jump to page zero.
        let set_state_addr = er_game_base::mem::game_data_addr($base, TITLE_SET_STATE_RVA, "TITLE_SET_STATE_RVA");
        if set_state_addr != TITLE_OWNER_SCAN_START_ADDRESS {
            let set_state: unsafe extern "system" fn(usize, i32) =
                unsafe { std::mem::transmute(set_state_addr) };
            unsafe { set_state($owner, target_state) };
        }
        own_stepper_enter_menu_build_phase();
        append_autoload_debug(format_args!(
            "own_stepper: STAGE1c bare-walk done (load_game_138=0x{:x} load_game_tree=0x{:x}) session(0x14458ff38)=0x{session:x} beginlogo_gate(0xb8)=0x{beginlogo_gate:x} -> SetState({target_state}) [{}] to build the FULL main menu zero-input (#{n}) slot={want_slot} gm=0x{gm:x} c30=0x{c30:x} b80={b80}",
            bare.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS),
            bare_tree.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS),
            if target_state == TITLE_STEP_BEGIN_LOGO {
                "BeginLogo 2->3->10 full menu"
            } else {
                "BeginTitle fallback (session null)"
            }
        ));
        // Keeps consts/statics shared with other drives referenced from this path.
        let _ = (
            CONTINUE_CONFIRM_RVA,
            B80_FULL_LOAD_INITIATOR_RVA,
            OWN_STEPPER_PHASE_MOUNT,
            OWN_STEPPER_PHASE_DRIVE,
            OWN_STEPPER_PHASE_CONTINUE,
            B80_DISPATCHER1_RVA,
            B80_DISPATCHER2_RVA,
            SYNTH_MMS_SKIP_APPLY_12A_OFFSET,
            SYNTH_MMS_DESER_SLOT_12C_OFFSET,
            SYNTH_MMS_SKIP_APPLY_ON,
            OWN_STEPPER_DRIVE_MAX,
            OWN_STEPPER_SHIM_OWNER_IDX,
            OWN_STEPPER_MOUNT_POLL_MAX,
            OWN_STEPPER_B80_RESIDENT,
            OWN_STEPPER_B80_PREVIEW_LANE,
            OWN_STEPPER_B80_IDLE,
            B80_POLL_RVA,
            B80_POLL_ARG_ZERO,
            B80_LANE1_DRIVER_RVA,
            B80_LOAD_SAVE_DATA_INITIATOR_RVA,
            DESERIALIZE_SLOT_RVA,
            BLANK_SAVE_CONTAINER_REQUEST_RVA,
            WORLD_WORKER_BUILD_RVA,
            crate::runtime_heap_allocator_ptr_or_null as fn() -> usize,
            WORLD_WORKER_BUILD_STATE,
            SYNTHETIC_STEP_STATE_OFFSET,
            FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
            GAME_MAN_REQUESTED_SLOT_B78_OFFSET,
            GAME_MAN_ARM_FLAG_B72_OFFSET,
            TITLE_OWNER_NEW_GAME_FLAG_284_OFFSET,
            TITLE_OWNER_PLAY_GAME_SLOT_OFFSET,
            DEFAULT_PLAY_GAME_MAP,
            TITLE_STEP_PLAY_GAME,
            &raw const OWN_STEPPER_SHIM,
            &raw const SYNTH_MMS_OWNER,
            &raw mut OWN_STEPPER_WORKER_THIS,
            &OWN_STEPPER_DRIVE_CALLS,
            &OWN_STEPPER_MOUNT_POLLS,
        );
        let _ = read_iodev;
        $pass_through(false);
        return;
    }
    if $phase == OWN_STEPPER_PHASE_MENU_BUILD {
        let waits =
            OWN_STEPPER_MENU_BUILD_WAITS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst) as u64;
        let menu_elapsed_ms = own_stepper_menu_build_elapsed_ms();
        let menu_build_timed_out = own_stepper_menu_build_timed_out();
        if let StartupModalBlockingState::Blocking {
            dialog,
            vtable,
            closing_latch,
        } = startup_modal_blocking_state()
        {
            if waits % OWN_STEPPER_LOG_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS as u64 {
                append_autoload_debug(format_args!(
                    "own_stepper: PHASE_MENU_BUILD startup modal still blocking dialog=0x{dialog:x} vt=0x{vtable:x} closing_latch={closing_latch} -- polling modal lifecycle, not a grace counter"
                ));
            }
            $pass_through(false);
            return;
        }
        // Zero-input d180 locate. The Load-Game item d180 is a MenuWindowJob whose +0xa8 functor's
        // _Do_call chains to dialog_factory 0x14081fe00; it exists in the job tree from build time,
        // so a read-only walk finds it without input. Its functor object is {_Func_impl vtable
        // 0x142ac9018 (1.16.2 0x142ac3ea8), capture[+8]=$owner+0x138} (capture 2026-06-17); the
        // factory reads the capture as the dialog owner. The first hit is latched into
        // MENU_LOAD_GAME_ITEM (cap_menu_item_update may latch it first) and stage 2 drives it via
        // MenuWindowJob::Update 0x1407ae4f0, which wires ctx item+0x10 from descriptor item+0x58.
        const D180_ROOT_E0: usize = 0xe0;
        const D180_ROOT_130: usize = 0x130;
        const D180_ROOT_138: usize = 0x138;
        const MENU_ITEM_LOADGAME_FUNCTOR_VTABLE_RVA: usize =
            ProfileLoadMenuRva::MenuLoadGameFunctorVtable as usize;
        if MENU_LOAD_GAME_ITEM.load(Ordering::SeqCst) == TITLE_OWNER_SCAN_START_ADDRESS
            && unsafe { title_scheduler_ready($owner, $base) }
        {
            const ITEM_FUNCTOR_A8: usize = MENU_ITEM_FUNCTOR_A8_OFFSET;
            const ITEM_CTX_10: usize = 0x10;
            const ITEM_RESULT_130: usize = 0x130;
            let verbose = OWN_STEPPER_TITLETOP_DUMPS
                .fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
                < OWN_STEPPER_TITLETOP_DUMP_CAP;
            let roots = [D180_ROOT_E0, D180_ROOT_130, D180_ROOT_138];
            for &root in roots.iter() {
                if let Some(item) =
                    unsafe { diagnostic_job_tree_walk($owner, $base, root, "d180-locate", verbose) }
                {
                    let null = TITLE_OWNER_SCAN_START_ADDRESS;
                    let functor =
                        unsafe { safe_read_usize(item + ITEM_FUNCTOR_A8) }.unwrap_or(null);
                    let fvt = if functor != null {
                        unsafe { safe_read_usize(functor) }.unwrap_or(null)
                    } else {
                        null
                    };
                    let fcap = if functor != null {
                        unsafe { safe_read_usize(functor + core::mem::size_of::<usize>()) }
                            .unwrap_or(null)
                    } else {
                        null
                    };
                    let ctx10 = unsafe { safe_read_usize(item + ITEM_CTX_10) }.unwrap_or(null);
                    let res130 = unsafe { safe_read_usize(item + ITEM_RESULT_130) }.unwrap_or(null);
                    MENU_LOAD_GAME_ITEM.store(item, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "own_stepper: ZERO-INPUT d180 LOCATED item=0x{item:x} via $owner+0x{root:x} functor=0x{functor:x} fvt=0x{fvt:x}(want $base+0x{:x}) fcap=0x{fcap:x}(want $owner+0x138=0x{:x}) ctx10=0x{ctx10:x} result130=0x{res130:x} -- latched, STAGE2 will native-Update it",
                        MENU_ITEM_LOADGAME_FUNCTOR_VTABLE_RVA,
                        $owner.wrapping_add(D180_ROOT_138)
                    ));
                    break;
                }
            }
        }
        // Stage 1d: open the main menu. The TitleTopDialog at $owner+0xe0 (vt 0x142b2b5d8) is
        // updated by 0x1409ac260 each frame: FadeIn -> Loop on anim-complete, and its Loop-ready
        // path (0x1409ac438) calls the open-menu registrar 0x1409b3be0, which sets the SM
        // [dialog+0xa60] to "TextFadeOut" and registers the rows. Firing the registrar from FadeIn
        // sets the latch [dialog+0xa40]=1 and blocks the native path for good (bd
        // titletopdialog-loop-ready-gate-2026), so probe the state by name with the game's own
        // is_in_state and self-fire only on the native precondition below.
        const MENU_JOB_HOLDER_E0: usize = TITLE_OWNER_MENU_HOLDER_E0_OFFSET;
        if MENU_ENTRIES_SEEN.load(Ordering::SeqCst) == MENU_ENTRIES_SEEN_NO {
            let dialog = unsafe { safe_read_usize($owner + MENU_JOB_HOLDER_E0) }
                .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
            let dialog_vt = if dialog != TITLE_OWNER_SCAN_START_ADDRESS {
                unsafe { safe_read_usize(dialog) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
            } else {
                TITLE_OWNER_SCAN_START_ADDRESS
            };
            // Only once $owner+0xe0 is the TitleTopDialog. Both sides fall back to 0 on failure, so
            // 0 must not count as a match.
            let title_top_dialog_vt = er_game_base::mem::game_data_addr($base, TITLE_TOP_DIALOG_VTABLE_RVA, "TITLE_TOP_DIALOG_VTABLE_RVA");
            if title_top_dialog_vt != TITLE_OWNER_SCAN_START_ADDRESS
                && dialog_vt == title_top_dialog_vt
            {
                // Receiver is the embedded SM at dialog+0xa60 (the registrar's `add rcx,0xa60; call`).
                let sm = dialog + TITLE_TOP_DIALOG_STATE_MACHINE_A60_OFFSET;
                // Function and descriptor both resolved through `game_data_addr`, never a raw
                // `base + RVA`; the native function dereferences the descriptor, so a refused (0)
                // one is not passed.
                let is_in_state_addr = er_game_base::mem::game_data_addr($base, TITLE_TOP_DIALOG_IS_IN_STATE_RVA, "TITLE_TOP_DIALOG_IS_IN_STATE_RVA");
                let in_state = |desc_rva: usize, what: &'static str| -> bool {
                    if is_in_state_addr == TITLE_OWNER_SCAN_START_ADDRESS {
                        return false;
                    }
                    let desc = er_game_base::mem::game_data_addr($base, desc_rva, what);
                    if desc == TITLE_OWNER_SCAN_START_ADDRESS {
                        return false;
                    }
                    let is_in_state: unsafe extern "system" fn(usize, usize) -> u8 =
                        unsafe { std::mem::transmute(is_in_state_addr) };
                    let answer = unsafe { is_in_state(sm, desc) };
                    answer != OWN_STEPPER_FALSE
                };
                let in_fadein = in_state(TITLE_STATE_DESC_FADEIN_RVA, "TITLE_STATE_DESC_FADEIN_RVA");
                let in_loop = in_state(TITLE_STATE_DESC_LOOP_RVA, "TITLE_STATE_DESC_LOOP_RVA");
                let in_textfadeout = in_state(
                    TITLE_STATE_DESC_TEXTFADEOUT_RVA,
                    "TITLE_STATE_DESC_TEXTFADEOUT_RVA",
                );
                let latch =
                    unsafe { safe_read_usize(dialog + TITLE_TOP_DIALOG_MENU_OPENED_A40_OFFSET) }
                        .map(|v| v & TITLE_TOP_DIALOG_LATCH_BYTE_MASK)
                        .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
                if waits % STAGE1D_RETRY_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS as u64 {
                    append_autoload_debug(format_args!(
                        "own_stepper: STAGE1d probe dialog=0x{dialog:x} sm=0x{sm:x} is_in_state=0x{is_in_state_addr:x} fadein={in_fadein} loop={in_loop} textfadeout={in_textfadeout} latch={latch} waits={waits} (self-fire open-menu on Loop+latch-clear; is_in_state=0x0 means the address was REFUSED for this build, not that the SM is in no state)"
                    ));
                }
                // Self-fire the registrar: headless with the modal suppressed, the SM sits in Loop
                // forever (the Loop-ready predicate wants the accept byte; latch=0 for 3000 waits,
                // 2026-06-17). Checked for 0 before becoming a function pointer.
                let open_menu_addr = er_game_base::mem::game_data_addr($base, TITLE_TOP_DIALOG_OPEN_MENU_RVA, "TITLE_TOP_DIALOG_OPEN_MENU_RVA");
                // Loop is not required. `TitleTopDialog::update` (1.16.2 `FUN_1409aac10`, 1.17
                // `FUN_1409abdb0`) calls the registrar from two sites:
                //   if (anim == "Loop" && dialog->a40 == 0) { ... accept ... OpenMenu(dialog); }
                //   LAB: if (FUN_140e85f50() && dialog->a40 == 0)   { ... OpenMenu(dialog); }
                // and the warm-rebuilt post-switch dialog never returns to Loop. FadeIn/TextFadeOut
                // stay excluded (the native function bails in both; firing there corrupts the SM),
                // and the a40 latch, shared by both sites, stays required. One-shot per switch.
                if !in_fadein
                    && !in_textfadeout
                    && latch == TITLE_OWNER_SCAN_START_ADDRESS
                    && open_menu_addr != TITLE_OWNER_SCAN_START_ADDRESS
                    && OWN_STEPPER_MENU_OPENED.load(Ordering::SeqCst) == OWN_STEPPER_MENU_OPENED_NO
                {
                    let open_menu: unsafe extern "system" fn(usize) =
                        unsafe { std::mem::transmute(open_menu_addr) };
                    unsafe { open_menu(dialog) };
                    OWN_STEPPER_MENU_OPENED.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                    // ms from T0 here is the headless boot-to-menu time.
                    timeline_event(
                        "T_menu_open",
                        n,
                        format_args!("dialog=0x{dialog:x} waits={waits}"),
                    );
                    append_autoload_debug(format_args!(
                        "own_stepper: STAGE1d self-fire open-menu 0x{open_menu_addr:x}(dialog=0x{dialog:x}) -- not-FadeIn/not-TextFadeOut + latch clear (the gate the native second call site uses; loop={in_loop}) waits={waits}"
                    ));
                }
            }
        }
        // Menu open: stay there, no fire and no SetState. (1.16.2 0x14078e1c0 is
        // CommandSelectDialog::Update, an in-game dialog, not the TitleTopDialog confirm router, so
        // its cursor [+0xb0c] / rows [+0x1290] offsets do not apply.)
        if OWN_STEPPER_MENU_OPENED.load(Ordering::SeqCst) != OWN_STEPPER_MENU_OPENED_NO {
            if OWN_STEPPER_TITLE_FIRED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
                == TITLE_OWNER_SCAN_START_ADDRESS
            {
                append_autoload_debug(format_args!(
                    "own_stepper: menu open zero-input; disproven title-confirm menu-drive is gated OFF (RTTI-corrected) -- STAY at open menu (NO-WRITE). Set er-quickload-legacy-disproven-menu-drive.txt to revisit the dead path."
                ));
            }
            // Recon-only fingerprint scan for the Load-Game entry; result discarded. Capped.
            if OWN_STEPPER_LOADGAME_SCANS.load(Ordering::SeqCst) < OWN_STEPPER_LOADGAME_SCAN_CAP
                && (waits % STAGE1D_RETRY_INTERVAL) == TITLE_OWNER_SCAN_START_ADDRESS as u64
            {
                OWN_STEPPER_LOADGAME_SCANS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                let _ = unsafe { scan_dialog_for_loadgame($owner, $base) };
            }
            if menu_build_timed_out {
                OWN_STEPPER_PHASE.store(OWN_STEPPER_PHASE_DONE, Ordering::SeqCst);
            }
            $pass_through(false);
            return;
        }
        // Unreachable while the menu-open branch above returns; kept as the hooked/tree-walk
        // fallback for finding the Load-Game leaf.
        let hooked = MENU_LOAD_GAME_ITEM.load(Ordering::SeqCst);
        // The rows are TitleTopDialog entries, not FD4 jobs: sample the entry vector read-only.
        if OWN_STEPPER_MENU_OPENED.load(Ordering::SeqCst) != OWN_STEPPER_MENU_OPENED_NO
            && OWN_STEPPER_TITLETOP_DUMPS.load(Ordering::SeqCst) < OWN_STEPPER_TITLETOP_DUMP_CAP
            && (waits % STAGE1D_RETRY_INTERVAL) == TITLE_OWNER_SCAN_START_ADDRESS as u64
        {
            OWN_STEPPER_TITLETOP_DUMPS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
            let (tt_load, tt_cont, tt_cursor) = unsafe { dump_titletop_menu_entries($owner, $base) };
            append_autoload_debug(format_args!(
                "own_stepper: STAGE1b titletop-entries load_game=0x{:x} continue=0x{:x} cursor={tt_cursor} (entries are dialog rows, not FD4 jobs)",
                tt_load.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS),
                tt_cont.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
            ));
        }
        // $owner+0x130 (BeginLogo commit target, 1.16.2 commit fn 0x140b0e530), then $owner+0xe0.
        let found = if hooked != TITLE_OWNER_SCAN_START_ADDRESS {
            Some(hooked)
        } else {
            unsafe {
                diagnostic_job_tree_walk(
                    $owner,
                    $base,
                    TITLE_OWNER_MENU_LIST_130_OFFSET,
                    "list130",
                    false,
                )
            }
            .or_else(|| unsafe {
                diagnostic_job_tree_walk(
                    $owner,
                    $base,
                    TITLE_OWNER_MENU_HOLDER_E0_OFFSET,
                    "built-tree",
                    false,
                )
            })
        };
        match found {
            Some(item) => {
                let _ = unsafe { diagnostic_menu_walk($owner, $base, "built-138", true) };
                let _ = unsafe {
                    diagnostic_job_tree_walk(
                        $owner,
                        $base,
                        TITLE_OWNER_MENU_LIST_130_OFFSET,
                        "list130",
                        true,
                    )
                };
                let _ = unsafe {
                    diagnostic_job_tree_walk(
                        $owner,
                        $base,
                        TITLE_OWNER_MENU_HOLDER_E0_OFFSET,
                        "built-tree",
                        true,
                    )
                };
                if MENU_LOAD_GAME_ITEM.load(Ordering::SeqCst) == TITLE_OWNER_SCAN_START_ADDRESS {
                    MENU_LOAD_GAME_ITEM.store(item, Ordering::SeqCst);
                }
                append_autoload_debug(format_args!(
                    "own_stepper: STAGE1b LOAD-GAME item identified=0x{item:x} after {waits} waits -- entering STAGE 2 load drive (slot={want_slot}) c30=0x{c30:x} b80={b80}"
                ));
                timeline_event(
                    "T_menu_built",
                    n,
                    format_args!("item=0x{item:x} c30=0x{c30:x}"),
                );
                own_stepper_enter_s2_phase(OWN_STEPPER_PHASE_S2_INVOKE);
            }
            None => {
                if menu_build_timed_out {
                    let _ = unsafe { diagnostic_menu_walk($owner, $base, "built138-timeout", true) };
                    let _ = unsafe {
                        diagnostic_job_tree_walk(
                            $owner,
                            $base,
                            TITLE_OWNER_MENU_LIST_130_OFFSET,
                            "list130-timeout",
                            true,
                        )
                    };
                    let _ = unsafe {
                        diagnostic_job_tree_walk(
                            $owner,
                            $base,
                            TITLE_OWNER_MENU_HOLDER_E0_OFFSET,
                            "built-tree-timeout",
                            true,
                        )
                    };
                    append_autoload_debug(format_args!(
                        "own_stepper: STAGE1b menu-build TIMEOUT after {waits} polls/{menu_elapsed_ms}ms -- Load-Game item not found; staying at title (NO-WRITE)"
                    ));
                    OWN_STEPPER_PHASE.store(OWN_STEPPER_PHASE_DONE, Ordering::SeqCst);
                }
            }
        }
        $pass_through(false);
        return;
    }
    if $phase == OWN_STEPPER_PHASE_S2_INVOKE
        || $phase == OWN_STEPPER_PHASE_S2_ACTIVATE
        || $phase == OWN_STEPPER_PHASE_S2_MOUNT_POLL
        || $phase == OWN_STEPPER_PHASE_S2_CONFIRM
    {
        // Stage 2: functor -> dialog -> load_activate -> native mount -> continue_confirm ->
        // SetState(5). Pass-through keeps STEP_MenuJobWait ticking the selector.
        unsafe { own_stepper_stage2($owner, $base, $gm, $want_slot, n, $framectx) };
        $pass_through(false);
        return;
    }
    $pass_through(false);
    }};
}

pub(super) use own_stepper_idx10_fallbacks;
