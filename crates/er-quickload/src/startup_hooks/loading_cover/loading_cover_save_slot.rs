use super::*;

/// Reads `CSNowLoadingHelperImp::load_done` off the NowLoading singleton. Despite the name this is a
/// load-complete latch, not "loading screen visible" (RE 2026-07-02): `Update` copies it from
/// `request_load_done` (raised by the map-load system), so it reads true after the load finishes and
/// lingers into gameplay. Not for the portrait overlay lifetime. Fault-guarded.
pub(crate) unsafe fn now_loading_active(base: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // The singleton is a 2.7.2.0 rva (0x3d67f48); `read_global_ptr` reads 0 on another build, where
    // a raw `base + RVA` read would return a neighbouring global.
    let helper = er_game_base::mem::read_global_ptr(
        base,
        RuntimeGlobalRva::NowLoadingSingleton as usize,
        "RuntimeGlobalRva::NowLoadingSingleton",
    );
    if helper == 0 || helper == null {
        return false;
    }
    let off = core::mem::offset_of!(CSNowLoadingHelperImp, load_done);
    unsafe { safe_read_usize(helper + off) }
        .map(|v| (v & 0xff) != 0)
        .unwrap_or(false)
}

/// Resolve the live `CSFakeLoadingScreenImp` (the render-pipeline cover plate) or 0. Singleton =
/// `*(base + FakeLoadingScreenSingleton)`. Fault-guarded.
pub(crate) unsafe fn fake_loading_screen_ptr(base: usize) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // 2.7.2.0 0x3d7b8f8; build-checked for the reason given on `now_loading_active`.
    let helper = er_game_base::mem::read_global_ptr(
        base,
        RuntimeGlobalRva::FakeLoadingScreenSingleton as usize,
        "RuntimeGlobalRva::FakeLoadingScreenSingleton",
    );
    if helper == 0 || helper == null {
        0
    } else {
        helper
    }
}

/// True while the `CSFakeLoadingScreenImp` cover plate is VISIBLE: `visible` (+0x8) & 0xff. This is the
/// render-pipeline cover the game draws to hide the world teardown/rebuild during a map load. Fault-guarded.
pub(crate) unsafe fn fake_loading_screen_visible(base: usize) -> bool {
    let helper = unsafe { fake_loading_screen_ptr(base) };
    if helper == 0 {
        return false;
    }
    unsafe { safe_read_usize(helper + FAKE_LOADING_SCREEN_VISIBLE_OFFSET) }
        .map(|v| (v & 0xff) != 0)
        .unwrap_or(false)
}

/// The portrait build + draw pipeline pauses only during active gameplay: the player has reached the
/// world, the current load has completed (`load_done`) and no loading cover is up. It re-engages for
/// every later loading screen (e.g. a System Quit -> Load Profile switch), which a bare
/// `IN_WORLD_REACHED` latch would not. Fault-guarded.
pub(crate) unsafe fn portrait_pipeline_idle_in_gameplay(base: usize) -> bool {
    // Idle while the game's ProfileSelect menu is open: it renders its own portraits, and our
    // drive/readback on top overflows the GX command queue.
    if SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst) != 0 {
        return true;
    }
    // Never idle while our own cover is on screen: it outlives the game's loading screen by the
    // release fade, and idling on the game's timeline froze the head 3.15 s before the cover came
    // down (br-20260906-001201-c84f, `frozen_before_cover_stop_ms=3150`). `BOOT_VIEW_DRAW_HITS != 0`
    // keeps a cover that never composited from pinning the pipeline on in gameplay.
    let cover_live = er_telemetry_core::counters::BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst) != 0
        && er_telemetry_core::counters::BOOT_VIEW_STOPPED.load(Ordering::SeqCst) == 0;
    if cover_live {
        return false;
    }
    IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES
        && unsafe { now_loading_active(base) }
        && !unsafe { fake_loading_screen_visible(base) }
}

/// True while the game's native now-loading screen is actively rendering -- CS::LoadingScreen::Update
/// ticked within the last ~250ms (LOADING_SCREEN_UPDATE_HITS increments each of its frames and stops the
/// instant the screen is destroyed). Keeps the portrait pipeline engaged through the native loading
/// screen: on a fast load PlayerIns resolves (IN_WORLD_REACHED) ~1.7s before the screen clears.
/// Wall-clock recency makes it safe to poll several times a frame.
pub(crate) fn native_loading_screen_active() -> bool {
    pub(crate) use er_telemetry_core::counters::LAST_HITS;
    static LAST_CHANGE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let now_ms = EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64;
    let hits = LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst);
    if LAST_HITS.swap(hits, Ordering::SeqCst) != hits {
        LAST_CHANGE_MS.store(now_ms, Ordering::SeqCst);
    }
    let last = LAST_CHANGE_MS.load(Ordering::SeqCst);
    last != 0 && now_ms.saturating_sub(last) < 250
}

/// Count profile-table renderers that currently hold a live character model (+0x778 valid). The game's
/// Load Profile menu builds all 10 (one per save), so this reads ~10 during the menu; our post-Continue
/// rebuild leaves only the loaded character's model live, so it reads 1 on the loading screen. The display
/// publish gates on `<= 1` to avoid reading back the wrong character. Fault-guarded.
pub(crate) unsafe fn count_live_profile_models(base: usize) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let mut n = 0usize;
    for s in 0..TITLE_PROFILE_SLOT_COUNT as i32 {
        let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s)) }.unwrap_or(0);
        if valid(r)
            && unsafe { safe_read_usize(r) }.unwrap_or(0)
                == er_game_base::mem::game_data_addr(
                    base,
                    TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                    "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                )
            && unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                .map(valid)
                .unwrap_or(false)
        {
            n += 1;
        }
    }
    n
}

/// Post-continue portrait: when the loading screen is up but the profile-renderer table is gone (never
/// built on a menu-free continue, or torn down by Continue), call the engine's own builder once to
/// repopulate the 10-slot table; the feed, look-at hook, draw and oracle all key off it. Latched per
/// load window.
pub(crate) unsafe fn maybe_build_profile_table_for_loading(base: usize) {
    if !portrait_overlay_enabled() {
        return;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if base == 0 || base == null {
        return;
    }
    // The renderer ctor snapshots the per-slot offscreen-size table, so building before the loaded
    // slot's row is patched leaves the target RT native-size (128 base * x2 supersample = observed
    // 256) for the window.
    if portrait_real_pixels_enabled()
        && !unsafe { patch_profile_offscreen_size_for_loaded_slot(base) }
    {
        return;
    }
    // Never build while the game's ProfileSelect menu owns a populated table. Once Continue teardown
    // has emptied it, the lingering window-owner flag is stale; build at once.
    let profile_select_window_open = SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst) != 0;
    // A ticking native LoadingScreen::Update means the menu is done. Waiting for the stale table to
    // drain built at +19011ms with Gauge_3 visible at +16650ms. The game's builder (0x1409b44b0,
    // 1.16.2 FUN_1409b2db0) delay-deletes the old 10 renderers before constructing new ones.
    let loading_screen_started = LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst) != 0
        && LOADING_SCREEN_BAR_ENABLED.load(Ordering::SeqCst) != 0
        && LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst) != 0;
    // A populated table is left alone and re-arms the latch for the next Continue teardown, except
    // when the native LoadingScreen is already ticking: that table is stale, so rebuild now.
    let t0 = unsafe { safe_read_usize(portrait_renderer_table_entry(base, 0)) }.unwrap_or(0);
    let populated = t0 != 0
        && t0 != null
        && unsafe { safe_read_usize(t0) }.unwrap_or(0)
            == er_game_base::mem::game_data_addr(
                base,
                TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
            );
    let force_loading_screen_rebuild = populated
        && loading_screen_started
        && PROFILE_LOADSCREEN_TABLE_OWNED.load(Ordering::SeqCst) == 0
        && PROFILE_LOADSCREEN_REBUILT.load(Ordering::SeqCst) == 0;
    if populated && !force_loading_screen_rebuild {
        PROFILE_TABLE_EMPTY_STREAK.store(0, Ordering::SeqCst);
        PROFILE_TABLE_WAS_POPULATED.store(1, Ordering::SeqCst);
        if PROFILE_LOADSCREEN_TABLE_OWNED.load(Ordering::SeqCst) == 0 {
            PROFILE_LOADSCREEN_REBUILT.store(0, Ordering::SeqCst);
        }
        return;
    }
    if populated {
        PROFILE_TABLE_EMPTY_STREAK.store(0, Ordering::SeqCst);
        PROFILE_TABLE_WAS_POPULATED.store(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "loading-portrait: native LoadingScreen already updating while profile table is still populated -- rebuilding loading-owned renderer immediately to close the leading portrait gap"
        ));
    } else if profile_select_window_open {
        append_autoload_debug(format_args!(
            "loading-portrait: ProfileSelect owner flag still set, but renderer table is empty -- treating as Continue teardown and building loading-owned renderer now"
        ));
    }
    // The menu's own teardown+rebuild is synchronous, so a table empty across ticks means Continue
    // teardown ran with no menu rebuild (~17s, before now-loading flips at ~21s on the gold save).
    let streak = if force_loading_screen_rebuild {
        0
    } else {
        PROFILE_TABLE_EMPTY_STREAK.fetch_add(1, Ordering::SeqCst) + 1
    };
    if PROFILE_LOADSCREEN_REBUILT.load(Ordering::SeqCst) != 0 {
        return; // already built our table for this load window
    }
    // The builder access-violates at the title before ResMan is up. Proof that it is up: the menu
    // built its table once (PROFILE_TABLE_WAS_POPULATED), or, on a menu-free autoload that never
    // shows ProfileSelect, an active native loading screen (the world is streaming).
    if PROFILE_TABLE_WAS_POPULATED.load(Ordering::SeqCst) == 0 && !loading_screen_started {
        return;
    }
    let nowload = unsafe { now_loading_active(base) };
    if !(force_loading_screen_rebuild
        || nowload
        || profile_select_window_open
        || loading_screen_started
        || streak >= PROFILE_TABLE_EMPTY_STREAK_BUILD_THRESHOLD)
    {
        return;
    }
    // Orphan reclaim backstop (the primary is at the switch confirm in
    // system_quit_arm_quickload_autoload). A prior window's spared renderer still in
    // PROFILE_SPARE_ORPHAN keeps rendering the previous character's head, which this window's
    // readback would publish. swap(0) keeps the two reclaim sites mutually exclusive.
    let orphan = PROFILE_SPARE_ORPHAN.swap(0, Ordering::SeqCst);
    if orphan != 0 {
        let deleted = unsafe { delay_delete_enqueue_renderer(orphan) };
        ownership_release(OwnedClass::SparedRenderer);
        append_autoload_debug(format_args!(
            "loading-portrait: reclaimed prior spared renderer 0x{orphan:x} at loading-table build via CSDelayDeleteMan enqueued={deleted} (second-load foreign-head backstop)"
        ));
    }
    // The engine's 10-slot builder (its teardown is a no-op on a null table). Each fresh
    // CSMenuProfModelRend self-registers its ResMan build/draw tasks and owns its own model.
    let builder: unsafe extern "system" fn() = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(PROFILE_TABLE_BUILDER_RVA, "PROFILE_TABLE_BUILDER_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    unsafe { builder() };
    // The CSNowLoadingHelperImp ctor/update observer is the overlay's primary end-of-cover signal
    // (update pulses stop when the tips+bar screen is dismissed); installed at every loading window.
    install_now_loading_helper_observer_hooks();
    // The mark+refresh feed runs every 240 ticks, longer than the post-Continue window; reset the
    // counter so it fires on the next force_profile_render_tick pass, and open the feed window.
    PROFILE_FORCE_TICK_COUNTER.store(0, Ordering::SeqCst);
    PROFILE_LOADSCREEN_FEED_TICKS.store(PROFILE_LOADSCREEN_FEED_WINDOW_TICKS, Ordering::SeqCst);
    PROFILE_LOADSCREEN_REBUILT.store(1, Ordering::SeqCst);
    PROFILE_LOADSCREEN_TABLE_OWNED.store(1, Ordering::SeqCst);
    PROFILE_LOADSCREEN_TABLE_BUILDS.fetch_add(1, Ordering::SeqCst);
    // Boot-epoch anchor for PORTRAIT_CONFIRM_TO_PUBLISH_MS_LAST (switches stamp PORTRAIT_CONFIRM_MS
    // at the confirm): the table build, ~90ms after the boot loading screen opens. Epoch 0 only, and
    // compare_exchange from 0 so a pending switch stamp is never clobbered.
    if crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst) == 0
    {
        let _ = er_telemetry_core::counters::PORTRAIT_CONFIRM_MS.compare_exchange(
            0,
            crate::boot_view_epoch_ms().max(1) as usize,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    append_autoload_debug(format_args!(
        "loading-portrait: profile table rebuild (trigger={} streak={streak}) -> called builder 0x{:x} to build our own renderers for the post-Continue portrait",
        if force_loading_screen_rebuild {
            "native-loading-screen"
        } else if nowload {
            "now-loading"
        } else if profile_select_window_open {
            "profile-window-empty"
        } else {
            "empty-streak"
        },
        er_game_base::mem::game_data_addr(
            base,
            PROFILE_TABLE_BUILDER_RVA,
            "PROFILE_TABLE_BUILDER_RVA"
        )
    ));
}

/// Kick the async character-model build for one profile slot: a per-slot replica of the body of the
/// engine's global refresh (dump `FUN_1409aa7d0`), which kicks all 10 slots and builds every save
/// character mid-load. Muting the others by writing their +0x754/+0x755 latches overflowed the GX
/// command queue. The replica runs the engine's per-slot sequence (record lookup, ChrAsm/model-source
/// config, FaceData copy, stream index, the two request latches); the other renderers stay
/// never-configured. Returns true when the kick fired.
pub(crate) unsafe fn kick_target_profile_slot(
    _base: usize,
    summary: usize,
    renderer: usize,
    slot: i32,
) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    if !valid(summary) || !valid(renderer) || !(0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&slot)
    {
        return false;
    }
    // One kick per slot value per load window (the engine's refresh-on-data-change). Re-kicking on a
    // cadence re-raised +0x754/+0x755 mid-pipeline and Wait_Play re-entered the rebuild forever (~1/s
    // rebuild storm). Keying on the slot still allows one corrective kick when ac0 flips from the
    // previous session's slot, and it must fire on a live (wrong-record) model.
    if PORTRAIT_KICK_SLOT_KEY.load(Ordering::SeqCst) == (slot + 1) as usize
        && PORTRAIT_KICK_RENDERER.load(Ordering::SeqCst) == renderer
    {
        return false;
    }
    // Engine parity: no kick while either request latch is set.
    if unsafe { safe_read_u8(renderer + 0x754) }.unwrap_or(1) != 0
        || unsafe { safe_read_u8(renderer + 0x755) }.unwrap_or(1) != 0
    {
        return false;
    }
    let record_of: unsafe extern "system" fn(usize, i32) -> usize = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(PROFILE_SUMMARY_RECORD_RVA, "PROFILE_SUMMARY_RECORD_RVA") {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let record = unsafe { record_of(summary, slot) };
    if !valid(record) {
        return false;
    }
    let set_model_source: unsafe extern "system" fn(usize, usize) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_MODEL_SOURCE_RVA,
                "PROFILE_RENDERER_SET_MODEL_SOURCE_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let facedata_buffer: unsafe extern "system" fn(usize, u8) -> usize = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(PROFILE_FACEDATA_BUFFER_RVA, "PROFILE_FACEDATA_BUFFER_RVA") {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let set_facedata: unsafe extern "system" fn(usize, usize) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_FACEDATA_RVA,
                "PROFILE_RENDERER_SET_FACEDATA_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let set_byte290: unsafe extern "system" fn(usize, u8) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_BYTE290_RVA,
                "PROFILE_RENDERER_SET_BYTE290_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let set_flag_one: unsafe extern "system" fn(usize, u8) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_FLAG_ONE_RVA,
                "PROFILE_RENDERER_SET_FLAG_ONE_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let set_byte294: unsafe extern "system" fn(usize, u8) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_BYTE294_RVA,
                "PROFILE_RENDERER_SET_BYTE294_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let set_stream_index: unsafe extern "system" fn(usize, u32) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_STREAM_INDEX_RVA,
                "PROFILE_RENDERER_SET_STREAM_INDEX_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let set_req_754: unsafe extern "system" fn(usize) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_REQ_754_RVA,
                "PROFILE_RENDERER_SET_REQ_754_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let set_req_755: unsafe extern "system" fn(usize) = unsafe {
        core::mem::transmute(
            match crate::gated_game_fn(
                PROFILE_RENDERER_SET_REQ_755_RVA,
                "PROFILE_RENDERER_SET_REQ_755_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let b290 = unsafe { safe_read_u8(record + PROFILE_SUMMARY_GENDER_OFFSET) }.unwrap_or(0);
    let b294 = unsafe { safe_read_u8(record + PROFILE_SUMMARY_FIELD_294_OFFSET) }.unwrap_or(0);
    // Latch semantics (static RE 2026-07-03): Wait_Request --754--> build pipeline --> Wait_Play
    // (live); Wait_Play routes 755/756 to STEP_Finish_Play, a 6-tick teardown (unregisters the
    // offscreen scene, destroys the model, clears 755+756). With no model yet, 754 is consumed at
    // once and an armed 755 destroys the fresh model six ticks into Wait_Play, so 755 is armed only
    // when a model is live.
    let model_live =
        unsafe { safe_read_usize(renderer + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0);
    unsafe {
        // Runs the whole native model-source sequence synchronously: ChrAsm::Copy from the record,
        // eight `EquipItemBySpecialIndex` clears (edx = {0,1,2,3,6,7,8,9} -- slots 4 and 5 are
        // skipped, so it is not a 0..9 sweep), then equip a freshly-resolved default (bare-body)
        // protector into slots 2 (hands) and 3 (legs). Nothing is re-equipped on top: the record's
        // ChrAsm already carries the character's own protector param ids, and the render path resolves
        // armor from those ids alone (see `runtime_chr_asm_image`; measured per frame by
        // `portrait_equip_oracle_sample`).
        set_model_source(renderer, record + PROFILE_SUMMARY_CHR_ASM_OFFSET);
        // The only window to undo it: see `er_loading_portrait_core::portrait_equip_restore`.
        er_loading_portrait_core::portrait_equip_restore_apply(
            renderer,
            record + PROFILE_SUMMARY_CHR_ASM_OFFSET,
            slot,
        );
        let fd = facedata_buffer(record + PROFILE_SUMMARY_FACE_DATA_OFFSET, 1);
        set_facedata(renderer, fd);
        set_byte290(renderer, b290);
        set_flag_one(renderer, 1);
        set_byte294(renderer, b294);
        set_stream_index(renderer, (slot as u32) * 2);
        set_req_754(renderer);
        if valid(model_live) {
            set_req_755(renderer);
        }
    }
    // Face-identity check: re-hash the record's inner FaceDataBuffer and compare it with the
    // fingerprint stored when the foreign-save preview wrote this slot. A mismatch means the model is
    // about to be built from another character's face. Telemetry only; probe watchers fail fast on it.
    let expected_face = PROFILE_PREVIEW_FACE_HASH[slot as usize].load(Ordering::SeqCst);
    if expected_face != 0 {
        PORTRAIT_FACE_IDENTITY_CHECKS.fetch_add(1, Ordering::SeqCst);
        let inner = record + PROFILE_SUMMARY_FACE_DATA_OFFSET + FACE_DATA_BUFFER_OFFSET;
        let bytes =
            unsafe { core::slice::from_raw_parts(inner as *const u8, FACE_DATA_BUFFER_TOTAL_SIZE) };
        let got = er_gfx::fnv1a64(bytes) as usize;
        if got != expected_face {
            let n = PORTRAIT_FACE_IDENTITY_MISMATCHES.fetch_add(1, Ordering::SeqCst) + 1;
            append_autoload_debug(format_args!(
                "loading-portrait: FACE-IDENTITY MISMATCH #{n} at build kick slot={slot}: record face hash 0x{got:x} != preview 0x{expected_face:x} -- the portrait would render the WRONG character"
            ));
        }
        // The only identity signal whose two sides come from different places (live record vs the
        // picked save's bytes), so it is what can falsify the same-identity bridge hold, whose own
        // predicate matches whenever the same slot is re-selected.
        er_loading_portrait_core::loading_portrait_bridge_hold_face_check(slot, got, expected_face);
    }
    PORTRAIT_KICK_SLOT_KEY.store((slot + 1) as usize, Ordering::SeqCst);
    PORTRAIT_KICK_RENDERER.store(renderer, Ordering::SeqCst);
    // Stamped on the game thread so the consume worker, which may not read game memory, can copy it
    // next to the bridge at publish. `record` is the summary record base (name UTF-16 at +0; kick log
    // record=0x92041c98 == summary 0x92041c80 + 0x18).
    PORTRAIT_TARGET_NAME_HASH.store(
        unsafe { portrait_record_name_hash(record) },
        Ordering::SeqCst,
    );
    let kicks = PROFILE_TARGET_KICKS.fetch_add(1, Ordering::SeqCst) + 1;
    if kicks <= 4 {
        append_autoload_debug(format_args!(
            "loading-portrait: per-slot build kick #{kicks} for LOADED slot {slot} (renderer=0x{renderer:x} record=0x{record:x}) -- global refresh not called, other slots stay unbuilt"
        ));
    }
    true
}

/// [`portrait_loaded_slot_confirmed`] collapsed to a bare slot index, with `0` standing in for
/// "nothing named a slot". Only for display-side readers, where a wrong slot reads inert (no model
/// is built for it). Anything that builds, captures or publishes must use
/// [`portrait_loaded_slot_confirmed`] and handle `None`.
pub(crate) fn portrait_loaded_slot() -> i32 {
    portrait_loaded_slot_confirmed().unwrap_or(0)
}

/// The loaded slot only when a real source names it, `None` while none is valid yet. The build
/// kick must use this form: a fallback-to-0 kicked a slot-0 build ~340ms before ac0 flipped to the
/// real slot (run anim-bind5), and the persisting foreign model then failed the
/// `count_live_profile_models == 1` gate for the rest of the load.
///
/// `GameMan.save_slot` (ac0) does not say which character is loading: the game's selector and our
/// `set_save_slot(picked)` both write it. Measured 2026-08-02 18:07: picked slot 5, ac0 set to 5,
/// the native selector then dragged ac0 to 9 while the request register held 5, and slot 9's face
/// stayed on the loading screen for 29.7 s. Sources, strongest first (host-tested in
/// `er_loading_portrait_core::portrait_target_slot_attributed`):
///   1. the user's on-screen save-picker pick, until that slot's load completes;
///   2. `GameMan+0xb78`, the native load-request register (`-1` is its no-request sentinel);
///   3. ac0.
///
/// The configured `OWN_STEPPER_SLOT` autoload hint is not a source: ranked beside measured reads it
/// latched slot 0 while slot 2 loaded (run br-20260831-014208-b1d6). With only the hint available
/// the answer is `None`. `INFERRED`: no live run has yet shown which face reached the screen.
pub(crate) fn portrait_loaded_slot_confirmed() -> Option<i32> {
    let ac0 = (unsafe { eldenring::cs::GameMan::instance() })
        .map(er_save_loader::GameManSaveAccess::save_slot)
        .unwrap_or(OWN_STEPPER_SLOT_NONE);
    // The boot pick outranks everything only for its own load: it is spent once the world exists
    // (`IN_WORLD_REACHED`, monotonic), or it would pin the portrait across every later switch. A
    // switch's own selection is handled upstream by `portrait_target_slot`.
    let picker = (IN_WORLD_REACHED.load(Ordering::SeqCst) != IN_WORLD_REACHED_YES)
        .then(missing_save_picker_selected_slot)
        .flatten();
    let gm = game_man_ptr_or_null();
    let request = (gm != TITLE_OWNER_SCAN_START_ADDRESS)
        .then(|| unsafe { safe_read_i32(gm + GAME_MAN_SLOT_SELECT_B78_OFFSET) })
        .flatten();
    let resolved = er_loading_portrait_core::portrait_target_slot_attributed(
        picker,
        request,
        Some(ac0),
        TITLE_PROFILE_SLOT_COUNT as i32,
    );
    // Per-window latch: the precedence above is re-evaluated on every kick and can change mid-window
    // (measured 2026-08-02 21:05: the picker term expired at IN_WORLD_REACHED, ac0=9 retargeted a
    // window already showing slot 0). The window keeps what it committed to, yielding only to
    // strictly stronger evidence, until `loading_portrait_window_reset_inner` releases it.
    let latched = match PORTRAIT_WINDOW_TARGET_SLOT.load(Ordering::SeqCst) {
        0 => None,
        packed => Some((packed - 1) as i32),
    };
    // A latch yields once per rank increase: ac0 (weakest) yields to the request register and to a
    // pick; a pick yields to nothing.
    let latched_source = er_loading_portrait_core::PortraitSlotSource::from_rank(
        PORTRAIT_WINDOW_TARGET_SOURCE.load(Ordering::SeqCst),
    );
    let decision = er_loading_portrait_core::portrait_window_target_slot_by_evidence(
        latched,
        latched_source,
        resolved,
    );
    let target = decision.slot;
    // Stored on every call: an agreeing resolution with stronger evidence tightens the latch.
    PORTRAIT_WINDOW_TARGET_SOURCE.store(
        decision.source.map_or(0, |source| source.rank()),
        Ordering::SeqCst,
    );
    PORTRAIT_WINDOW_TARGET_FROM_PICK.store(
        if decision.source == Some(er_loading_portrait_core::PortraitSlotSource::UserPick) {
            PORTRAIT_WINDOW_TARGET_PICK_YES
        } else {
            PORTRAIT_WINDOW_TARGET_PICK_NO
        },
        Ordering::SeqCst,
    );
    let source_label = decision.source.map_or("none", |source| source.label());
    if decision.latching
        && let Some(slot) = target
    {
        PORTRAIT_WINDOW_TARGET_SLOT.store(slot as usize + 1, Ordering::SeqCst);
        if latched.is_some() {
            if decision.promoted_by_pick {
                PORTRAIT_WINDOW_TARGET_PICK_PROMOTIONS.fetch_add(1, Ordering::SeqCst);
            }
            append_autoload_debug(format_args!(
                "loading-portrait: window PROMOTED portrait target {} -> {slot} on stronger evidence src={source_label} (was src={} picker={picker:?} b78={request:?} ac0={ac0}) -- the earlier latch rested on weaker evidence than this",
                latched.unwrap_or(-1),
                latched_source.map_or("none", |source| source.label())
            ));
        } else {
            append_autoload_debug(format_args!(
                "loading-portrait: window LATCHED portrait target slot {slot} src={source_label} (picker={picker:?} b78={request:?} ac0={ac0}) -- held until this loading screen closes, or until strictly better evidence arrives"
            ));
        }
    } else if let (Some(held), Some((fresh, fresh_source))) = (target, resolved)
        && held != fresh
        && PORTRAIT_WINDOW_RETARGETS_SUPPRESSED.fetch_add(1, Ordering::SeqCst) == 0
    {
        append_autoload_debug(format_args!(
            "loading-portrait: SUPPRESSED a mid-window retarget {held} -> {fresh} (held src={source_label} vs fresh src={} picker={picker:?} b78={request:?} ac0={ac0}) -- the fresh read is no better evidence than what this window already committed to",
            fresh_source.label()
        ));
    }
    target
}

/// Torn-readback score: average absolute vertical luma step across the masked (alpha != 0, head)
/// region of a readback RGBA frame. A clean render varies smoothly row to row; a torn readback (rows
/// captured mid-GPU-write) has per-row discontinuities. Returns 0..255, 0 with no masked content.
/// Columns are subsampled by 2; every row is compared so single-row tears register.
pub(crate) fn portrait_tear_score(cpx: &[u8], w: usize, h: usize) -> usize {
    if w < 2 || h < 2 || cpx.len() < w * h * 4 {
        return 0;
    }
    let luma = |i: usize| -> i32 {
        let p = i * 4;
        (cpx[p] as i32 * 30 + cpx[p + 1] as i32 * 59 + cpx[p + 2] as i32 * 11) / 100
    };
    let mut sum = 0u64;
    let mut n = 0u64;
    let mut y = 1;
    while y < h {
        let mut x = 0;
        while x < w {
            let i = y * w + x;
            if cpx[i * 4 + 3] != 0 {
                let d = (luma(i) - luma((y - 1) * w + x)).unsigned_abs() as u64;
                sum += d;
                n += 1;
            }
            x += 2;
        }
        y += 1;
    }
    sum.checked_div(n).unwrap_or(0) as usize
}

/// The slot whose portrait the loading-screen pipeline should target (spare + render + display): the
/// character the user just selected for a System->Quit->Load switch
/// (`SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT`, set at the confirm press -- known before the deserialize
/// flips ac0), else `portrait_loaded_slot()`. At the confirm the new slot's renderer is already live in
/// the ProfileSelect table while ac0 still names the old character until the reload deserializes.
pub(crate) fn portrait_target_slot() -> i32 {
    let sel = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
    if sel <= i32::MAX as usize {
        let sel = sel as i32;
        if (0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&sel) {
            return sel;
        }
    }
    portrait_loaded_slot()
}

/// Character-identity semaphore for the loading-screen portrait, from RAM identity rather than pixels.
///   Our side  = the ProfileSummary record of the slot our portrait targets: stored name + saved map
///               (record+0x30).
///   Game side = the live character: PlayerGameData name (`char_fingerprint`) + GameMan c30 map.
/// The two live in distinct memory, so a wrong-slot render or a wrong-character load makes them
/// disagree. On a mismatch, records the oracle and a crash-log line; it faults deliberately only in
/// fail-fast mode. Gated on a real loaded character and a real record.
pub(crate) unsafe fn portrait_render_slot_semaphore(base: usize, render_target_slot: i32) {
    use er_loading_portrait_core::portrait_identity::packed_maps_disagree;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;

    if !unsafe { char_fingerprint(base).0 } {
        return; // no real character loaded yet -- pre-load transient.
    }
    let gdm = game_data_man_ptr_or_null();
    if gdm == null {
        return;
    }
    let pgd =
        unsafe { safe_read_usize(gdm + GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET) }.unwrap_or(null);
    if pgd == null {
        return;
    }
    let (live_name, live_len) = unsafe { read_utf16_name_units(pgd + PGD_NAME_9C_OFFSET) };
    let gm = game_man_ptr_or_null();
    let live_map = if gm != null {
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(-1)
    } else {
        -1
    };

    if !(0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&render_target_slot) {
        return;
    }
    let profile_summary =
        unsafe { safe_read_usize(gdm + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(null);
    if profile_summary == null {
        return;
    }
    let rec = profile_summary_record_address(profile_summary, render_target_slot as usize);
    let (our_name, our_len) = unsafe { read_utf16_name_units(rec) };
    if utf16_name_empty_like(&our_name, our_len) {
        return; // our target slot stores no real character -- nothing meaningful to compare.
    }
    let our_map = unsafe { safe_read_i32(rec + PROFILE_SUMMARY_MAP_OFFSET) }.unwrap_or(-1);

    // Name is the character identity and carries the check on its own.
    let name_match = our_len == live_len && our_name[..our_len] == live_name[..live_len];

    // Map is a second discriminator only for a record our preview wrote. Our preview writes
    // record+0x30 from the body's saved `BlockId` (what deserializes into c30); a game-written record
    // is filled from `GetCurrentMapId` (0x140262280; 1.16.2 `FUN_140262270`), and 65 of 726 corpus
    // slots legitimately differ (body 0x0e000000, record 0x1c000000). `PROFILE_PREVIEW_FACE_HASH`
    // marks our records (set with the +0x30 write, cleared with the preview); a preview that found no
    // face leaves it 0, a missed detection rather than a false alarm. A packed BlockId's sign bit is
    // bit 7 of its areaId, so plausibility is an areaId range, not `> 0`.
    let record_is_ours =
        PROFILE_PREVIEW_FACE_HASH[render_target_slot as usize].load(Ordering::SeqCst) != 0;
    let map_mismatch = record_is_ours && packed_maps_disagree(our_map, live_map);
    if name_match && !map_mismatch {
        return; // our portrait's character == the loaded character (RAM identity match).
    }

    // The failure line carries everything needed to tell a wrong-character render from a pre-load
    // transient without a second log.
    let gm_ptr = game_man_ptr_or_null();
    let ac0 = (unsafe { eldenring::cs::GameMan::instance() })
        .map(er_save_loader::GameManSaveAccess::save_slot)
        .unwrap_or(OWN_STEPPER_SLOT_NONE);
    let b78 = if gm_ptr != null {
        unsafe { safe_read_i32(gm_ptr + GAME_MAN_SLOT_SELECT_B78_OFFSET) }.unwrap_or(i32::MIN)
    } else {
        i32::MIN
    };
    let quickload_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    let fresh_deser = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst);
    // `ac0`/`b78` are what the registers read now; the window latched its target earlier from
    // whatever they read then, so the latch provenance goes on the same line.
    let window_latch = match PORTRAIT_WINDOW_TARGET_SLOT.load(Ordering::SeqCst) {
        0 => -1,
        packed => (packed - 1) as i32,
    };
    let window_src = er_loading_portrait_core::PortraitSlotSource::from_rank(
        PORTRAIT_WINDOW_TARGET_SOURCE.load(Ordering::SeqCst),
    )
    .map_or("none", |source| source.label());
    let window_from_pick =
        PORTRAIT_WINDOW_TARGET_FROM_PICK.load(Ordering::SeqCst) == PORTRAIT_WINDOW_TARGET_PICK_YES;
    let window_promotions = PORTRAIT_WINDOW_TARGET_PICK_PROMOTIONS.load(Ordering::SeqCst);
    let window_suppressed = PORTRAIT_WINDOW_RETARGETS_SUPPRESSED.load(Ordering::SeqCst);
    let provenance = format!(
        "window_latch={window_latch} window_src={window_src} from_pick={window_from_pick} promotions={window_promotions} retargets_suppressed={window_suppressed}"
    );
    let cond = ((!name_match) as usize) | ((map_mismatch as usize) << 1);
    // areaId (the high byte): the low byte of a packed BlockId is the indexId, 0 on nearly every map.
    PORTRAIT_RENDER_SEMAPHORE_STATE.store(
        ((render_target_slot as u32 as usize) << 16)
            | ((er_loading_portrait_core::portrait_identity::packed_map_area_id(our_map) as usize)
                << 8)
            | cond,
        Ordering::SeqCst,
    );
    let our_text = String::from_utf16_lossy(&our_name[..our_len]);
    let live_text = String::from_utf16_lossy(&live_name[..live_len]);
    if PORTRAIT_RENDER_SEMAPHORE_LOGGED.swap(1, Ordering::SeqCst) == 0 {
        append_crash_log(format_args!(
            "PORTRAIT-IDENTITY-SEMAPHORE FAIL: our portrait targets slot={render_target_slot} (record name='{our_text}' len={our_len} map=0x{our_map:x}) but the LOADED character is name='{live_text}' len={live_len} map=0x{live_map:x} -- name_match={name_match} map_mismatch={map_mismatch} record_is_ours={record_is_ours} ac0={ac0} b78={b78} {provenance} quickload_phase={quickload_phase} fresh_deser={fresh_deser}. Our portrait is not the loaded character (er-effects-rs-j3r); deliberate fault only if ER_QUICKLOAD_FAIL_FAST=1"
        ));
        append_autoload_debug(format_args!(
            "PORTRAIT-IDENTITY-SEMAPHORE FAIL: target_slot={render_target_slot} record(name='{our_text}' len={our_len} map=0x{our_map:x}) vs loaded(name='{live_text}' len={live_len} map=0x{live_map:x}) name_match={name_match} map_mismatch={map_mismatch} record_is_ours={record_is_ours} ac0={ac0} b78={b78} {provenance} quickload_phase={quickload_phase} fresh_deser={fresh_deser}"
        ));
    }
    if crate::crashlog::deliberate_fail_fast_enabled() {
        // Deliberate null-page fault: crash_vectored_handler logs full context, returns
        // EXCEPTION_CONTINUE_SEARCH, and the run terminates.
        unsafe {
            core::ptr::write_volatile(PORTRAIT_RENDER_SEMAPHORE_FAULT_ADDR as *mut u8, 0u8);
        }
    }
}

pub(crate) use er_telemetry_core::counters::PORTRAIT_FACE_IDENTITY_CHECKS;
pub(crate) use er_telemetry_core::counters::PORTRAIT_FACE_IDENTITY_MISMATCHES;
#[cfg(feature = "quit-rows")]
pub(crate) const SYSTEM_QUIT_SAVE_SWAP_POLL_INTERVAL_TICKS: usize = 30;

/// The save-swap ledger, which two different features write halves of.
///
/// `rows_staged` / `rows_summary_ptr` / `rows_snapshot` are the save picker's staged browse
/// rows and are written whenever the picker is open. Everything else -- the armed flag, the
/// original bytes and stamp, the candidate and its preview -- is the character switch's, and
/// only a cloned row can start one, so with the rows off the swap half has no writer or reader.
/// Both halves are taken under one lock.
#[cfg_attr(not(feature = "quit-rows"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct SystemQuitSaveSwapState {
    pub(crate) armed: bool,
    pub(crate) path: String,
    pub(crate) original_bytes: Vec<u8>,
    pub(crate) original_hash: u64,
    pub(crate) original_len: u64,
    pub(crate) original_modified_ns: u128,
    pub(crate) candidate_bytes: Vec<u8>,
    pub(crate) candidate_hash: u64,
    pub(crate) candidate_slot_mask: usize,
    pub(crate) candidate_stats_utf16: Vec<Vec<u16>>,
    pub(crate) preview_applied: bool,
    pub(crate) committed: bool,
    /// The candidate bytes were written a second time, after the game's return-title save finished
    /// (same-slot clobber fix; see `system_quit_save_swap_recommit_after_return_title_save`).
    pub(crate) recommitted: bool,
    pub(crate) summary_ptr: usize,
    pub(crate) summary_snapshot: Vec<u8>,
    // Save-picker row staging, separate from the preview above. The picker writes its browse rows
    // into the live `CS::ProfileSummary` (`save_picker_write_row_records` zeroes each 0x2a0-byte
    // record and copies the label into the name), destroying face data (+0x38), ChrAsm (+0x1a8),
    // level (+0x24) and map (+0x30); they are restored on every exit. Only the preview may be
    // suppressed by `committed`, so the staging keeps its own latch and snapshot, restored
    // unconditionally.
    /// The live ProfileSummary currently holds picker browse-row labels, not the game's records.
    pub(crate) rows_staged: bool,
    /// The allocation `rows_snapshot` was taken from; a restore refuses to write anywhere else.
    pub(crate) rows_summary_ptr: usize,
    /// The `PROFILE_SUMMARY_TOTAL_BYTES` image of that allocation as it looked before the first
    /// staging of the current picker session. Re-taken per session (every restore clears the latch):
    /// a stale one would resurrect a previous save container's records.
    pub(crate) rows_snapshot: Vec<u8>,
}

pub(crate) static SYSTEM_QUIT_SAVE_SWAP_STATE: OnceLock<Mutex<SystemQuitSaveSwapState>> =
    OnceLock::new();

pub(crate) fn system_quit_save_swap_state() -> &'static Mutex<SystemQuitSaveSwapState> {
    SYSTEM_QUIT_SAVE_SWAP_STATE.get_or_init(|| Mutex::new(SystemQuitSaveSwapState::default()))
}

pub(crate) fn system_quit_save_swap_lock() -> std::sync::MutexGuard<'static, SystemQuitSaveSwapState>
{
    system_quit_save_swap_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn system_quit_hash_bytes(bytes: &[u8]) -> u64 {
    er_game_base::fnv1a::fnv1a64(bytes)
}

pub(crate) fn system_quit_file_stamp(path: &str) -> Option<(u64, u128)> {
    let meta = fs::metadata(path).ok()?;
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((meta.len(), modified_ns))
}

pub(crate) fn system_quit_save_swap_arm_original(path: &str) -> bool {
    let Ok(bytes) = fs::read(path) else {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: failed to snapshot active save '{path}' before opening replacement folder"
        ));
        return false;
    };
    let Some((len, modified_ns)) = system_quit_file_stamp(path) else {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: failed to stat active save '{path}' before opening replacement folder"
        ));
        return false;
    };
    let hash = system_quit_hash_bytes(&bytes);
    let mut st = system_quit_save_swap_lock();
    // The picker's staged rows can already be on screen at a re-arm, so their snapshot survives
    // this reset.
    let (rows_staged, rows_summary_ptr, rows_snapshot) = (
        st.rows_staged,
        st.rows_summary_ptr,
        core::mem::take(&mut st.rows_snapshot),
    );
    *st = SystemQuitSaveSwapState {
        armed: true,
        path: path.to_owned(),
        original_bytes: bytes,
        original_hash: hash,
        original_len: len,
        original_modified_ns: modified_ns,
        rows_staged,
        rows_summary_ptr,
        rows_snapshot,
        ..SystemQuitSaveSwapState::default()
    };
    append_autoload_debug(format_args!(
        "system-quit-save-swap: armed active-save snapshot path='{path}' len={len} hash=0x{hash:016x}; replacement preview will restore this file unless a foreign slot is selected"
    ));
    true
}
