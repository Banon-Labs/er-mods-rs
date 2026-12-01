//! Making the profile model render, so the loading screen has a portrait to show.
//!
//! Resolves the offscreen render target for the slot being loaded, drives the native profile
//! renderer until it has built a head, and keeps the spare renderer and the table builder from
//! tearing that work down underneath it.

use super::*;

/// Patch the target slot's profile offscreen RT size before any post-Continue profile renderer is
/// constructed. The constructor snapshots this table; patching after `PROFILE_TABLE_BUILDER_RVA` runs is
/// too late and produces the 256x256 loading-screen portrait. Returns true only when the target
/// slot is known and its row is confirmed at the configured target size.
///
/// During a switch this is the selected slot, not the loaded one: the loaded slot still names the
/// old character, whose row was patched at boot, while the selected row stayed native 128 (x2
/// supersample = 256x256; run 20260730-202840).
pub(crate) unsafe fn patch_profile_offscreen_size_for_loaded_slot(base: usize) -> bool {
    if !portrait_real_pixels_enabled() {
        return true;
    }
    let target = if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
    {
        portrait_target_slot()
    } else {
        let Some(loaded) = portrait_loaded_slot_confirmed() else {
            return false;
        };
        loaded
    };
    unsafe { patch_profile_offscreen_size_for_slot(base, target) }
}

/// Row-level worker for [`patch_profile_offscreen_size_for_loaded_slot`]; also called eagerly from the
/// switch retarget (`portrait_retarget_and_rearm_for_switch`) the moment the selected slot is known.
/// Idempotent per slot via `PROFILE_SIZE_PATCHED`.
pub(crate) unsafe fn patch_profile_offscreen_size_for_slot(base: usize, target: i32) -> bool {
    if !portrait_real_pixels_enabled() {
        return true;
    }
    if !(0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&target) {
        return false;
    }
    let bit = 1usize << (target as usize);
    if PROFILE_SIZE_PATCHED.load(Ordering::SeqCst) & bit != 0 {
        return true;
    }
    // Resolved, not added: this `.data` table is written below, and the
    // `PROFILE_OFFSCREEN_SIZE_INIT` value check is a filter, not a build gate. `_offset` keeps a
    // refusal at 0 for every row rather than `row_index * 16`.
    let row = er_game_base::mem::game_data_addr_offset(
        base,
        PROFILE_OFFSCREEN_SIZE_TABLE_RVA,
        "PROFILE_OFFSCREEN_SIZE_TABLE_RVA",
        target as usize * PROFILE_OFFSCREEN_SIZE_TABLE_STRIDE,
    );
    if row == 0 {
        append_autoload_debug(format_args!(
            "portrait-res: REFUSED -- PROFILE_OFFSCREEN_SIZE_TABLE_RVA 0x{PROFILE_OFFSCREEN_SIZE_TABLE_RVA:x} \
             is refused on this build (not 2.7.2.0); the offscreen size stays native for slot {target}"
        ));
        return false;
    }
    let cur = unsafe { safe_read_usize(row) }.unwrap_or(0);
    let size_target = profile_offscreen_size_target();
    let patched = if cur == size_target {
        true
    } else if cur == PROFILE_OFFSCREEN_SIZE_INIT {
        unsafe {
            core::ptr::write_volatile(row as *mut u64, size_target as u64);
            core::ptr::write_volatile(
                (row + PROFILE_OFFSCREEN_SIZE_SUPERSAMPLE_FLAG_OFFSET) as *mut u8,
                0,
            );
        }
        true
    } else {
        false
    };
    if patched {
        PROFILE_SIZE_PATCHED.fetch_or(bit, Ordering::SeqCst);
    }
    let target_w = size_target & 0xffff_ffff;
    let target_h = (size_target >> 32) & 0xffff_ffff;
    append_autoload_debug(format_args!(
        "portrait-res: pre-builder target slot {target} row=0x{cur:x} patched={} -> base {target_w}x{target_h}, native supersample off (expected RT {target_w}x{target_h}); other slots left native 128",
        if patched { 1 } else { 0 }
    ));
    patched
}

fn incoming_portrait_slot_pending(phase: usize, selected: usize, fresh_deser: usize) -> bool {
    phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
        || (selected < TITLE_PROFILE_SLOT_COUNT && fresh_deser == 0)
}

pub(crate) unsafe fn force_profile_render_tick(base: usize, _slot: i32) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if base == 0 || base == null {
        return;
    }
    // Paused only during gameplay, and never while the native loading screen renders:
    // IN_WORLD_REACHED flips ~1.7s early on a fast load.
    if unsafe { portrait_pipeline_idle_in_gameplay(base) } && !native_loading_screen_active() {
        return;
    }
    let valid = |p: usize| p != 0 && p != null;
    // Before the table-ready guard below, which would early-return on the torn-down post-Continue
    // table.
    unsafe { maybe_build_profile_table_for_loading(base) };
    // The stats text bitmap (game menu font) the loading cover composites in place of the tips.
    if portrait_overlay_enabled() {
        unsafe { maybe_build_stats_text() };
    }
    // The pre-Continue/ProfileSelect renderer is not our portrait source: nothing below runs until
    // the loading-screen-owned table exists.
    if PROFILE_LOADSCREEN_TABLE_OWNED.load(Ordering::SeqCst) == 0 {
        return;
    }
    // ProfileSummary = GameDataMan -> slot-manager container.
    let gdm = game_data_man_ptr_or_null();
    if !valid(gdm) {
        return;
    }
    let summary = unsafe { safe_read_usize(gdm + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(0);
    if !valid(summary) {
        return;
    }
    // Slot->name dump, once per run, so per-window anomalies can be joined to characters.
    if PROFILE_SLOT_NAMES_DUMPED.load(Ordering::SeqCst) == 0 {
        // Latched only once a real name is readable: this runs before the boot ProfileSummary read
        // (~+16s).
        let mut names: Vec<String> = Vec::with_capacity(TITLE_PROFILE_SLOT_COUNT);
        let mut any_real = false;
        for s in 0..TITLE_PROFILE_SLOT_COUNT {
            let rec = profile_summary_record_address(summary, s);
            let (units, len) = unsafe { read_utf16_name_units(rec) };
            let name = if utf16_name_empty_like(&units, len) {
                "(empty)".to_owned()
            } else {
                any_real = true;
                String::from_utf16_lossy(&units[..len])
            };
            names.push(format!("{s}={name}"));
        }
        if any_real {
            PROFILE_SLOT_NAMES_DUMPED.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!("profile-slot-names: {}", names.join(" ")));
        }
    }
    // The renderer table is populated at the TitleTopDialog ctor (main menu); refresh before then
    // AVs at refresh+0x54 (2.7.2.0 0x9abd24, 1.16.2 0x9aa6d4). Slot 0 must be a valid
    // CSMenuProfModelRend.
    let probe = unsafe { safe_read_usize(portrait_renderer_table_entry(base, 0)) }.unwrap_or(0);
    if !valid(probe)
        || unsafe { safe_read_usize(probe) }.unwrap_or(0)
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
            )
    {
        return;
    }
    // Immediate build kick: the cadence below can run before the boot ProfileSummary read makes the
    // target slot real (~+17s), leaving +0x754 at 0 and no model in the brief loading window
    // (req754=0 req755=0 model=0x0). Edge-triggered: once the slot's fingerprint is real and +0x754
    // is still 0, mark and kick it off-cadence and open the feed window; idempotent once +0x754 is
    // set. Target slot only: during a switch `GameMan.save_slot` still names the outgoing character.
    let quickload_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    let selected_slot = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
    let fresh_deser = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst);
    // The phase can return to idle during the clean-title handoff before the selected slot's
    // deserialize, so the selected slot stays authoritative until that deserialize completes.
    let target_slot = if incoming_portrait_slot_pending(quickload_phase, selected_slot, fresh_deser)
    {
        portrait_target_slot()
    } else {
        let Some(loaded) = portrait_loaded_slot_confirmed() else {
            return;
        };
        loaded
    };
    if !(0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&target_slot) {
        return;
    }
    // Compare against the live character only once a load has completed. ac0 is not that signal:
    // `own_load/loaders.rs` calls `SetSaveSlot(picked)` (2.7.2.0 0x14067bb10, a pure field store)
    // ~5s before the deserialize. Instead:
    //   * switch: the picked slot's fresh deserialize completed;
    //   * boot:   c30 is a real saved map (not the m10 new-game default) and `GameMan+0xb78` is back
    //             at its no-request sentinel.
    let deserialize_completed =
        if incoming_portrait_slot_pending(quickload_phase, selected_slot, fresh_deser) {
            fresh_deser == 1
        } else {
            let gm = game_man_ptr_or_null();
            gm != TITLE_OWNER_SCAN_START_ADDRESS
                && unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }
                    .is_some_and(|c30| c30 != FULLREAD_C30_M10_DEFAULT && c30 != 0)
                && unsafe { safe_read_i32(gm + GAME_MAN_SLOT_SELECT_B78_OFFSET) }
                    .is_some_and(|b78| b78 < 0)
        };
    if deserialize_completed {
        unsafe { portrait_render_slot_semaphore(base, target_slot) };
    }
    // Armor-resolution oracle: publishes the four EquipParamProtector rows the model build will
    // request, from the same `target_slot` the kick and bake capture use. Read-only.
    unsafe { portrait_equip_oracle_sample(base, summary, target_slot) };
    {
        let mark: unsafe extern "system" fn(usize, i32) -> u8 = unsafe {
            core::mem::transmute(
                match crate::gated_game_fn(PROFILE_MARK_SLOT_USED_RVA, "PROFILE_MARK_SLOT_USED_RVA")
                {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let mut kicked = 0u32;
        let mut kicked_mask = 0u32;
        for s in 0..10i32 {
            // Target only (see the cadence loop).
            if s != target_slot {
                continue;
            }
            if !unsafe { profile_slot_fingerprint(s).0 } {
                continue;
            }
            let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s)) }.unwrap_or(0);
            if !valid(r)
                || unsafe { safe_read_usize(r) }.unwrap_or(0)
                    != er_game_base::mem::game_data_addr(
                        base,
                        TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                        "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                    )
            {
                continue;
            }
            // +0x754 is the refresh's "load-requested" latch; non-zero means already kicked.
            if unsafe { safe_read_u8(r + 0x754) }.unwrap_or(0xff) != 0 {
                continue;
            }
            let _ = unsafe { mark(summary, s) };
            if unsafe { kick_target_profile_slot(base, summary, r, s) } {
                kicked += 1;
                kicked_mask |= 1 << s;
            }
        }
        if kicked > 0 {
            PROFILE_LOADSCREEN_FEED_TICKS
                .store(PROFILE_LOADSCREEN_FEED_WINDOW_TICKS, Ordering::SeqCst);
            if PROFILE_REAL_SLOT_KICK_LOGGED.swap(1, Ordering::SeqCst) == 0 {
                append_autoload_debug(format_args!(
                    "force-profile-render: IMMEDIATE build kick -- {kicked} real slot(s) (mask=0x{kicked_mask:x}) became available with req754=0; marked + per-slot kicked off-cadence + opened feed window (summary=0x{summary:x})"
                ));
            }
        }
    }
    // Model build cadence: mark + kick every 240 ticks, every 8 while the post-Continue feed window
    // is open. Idempotent via +0x754, so each model builds once and stays live, as the draw needs.
    let counter = PROFILE_FORCE_TICK_COUNTER.fetch_add(1, Ordering::SeqCst);
    let feed_window = PROFILE_LOADSCREEN_FEED_TICKS.load(Ordering::SeqCst) > 0;
    if feed_window {
        PROFILE_LOADSCREEN_FEED_TICKS.fetch_sub(1, Ordering::SeqCst);
    }
    if counter.is_multiple_of(240) || (feed_window && counter.is_multiple_of(8)) {
        let log_this = counter.is_multiple_of(240);
        let mark: unsafe extern "system" fn(usize, i32) -> u8 = unsafe {
            core::mem::transmute(
                match crate::gated_game_fn(PROFILE_MARK_SLOT_USED_RVA, "PROFILE_MARK_SLOT_USED_RVA")
                {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let mut marked = 0u32;
        for s in 0..10i32 {
            // Target only: ten live renderers' draw tasks overran the 192-slot GX command queue
            // (null-slot-write crash at 0x1aee465 on 2.7.2.0, 0x1aeaf05 on 1.16.2), whatever the RT
            // size.
            if s != target_slot {
                continue;
            }
            // Real character (level>=1, non-empty name): never mark before the boot ProfileSummary
            // read populates the slot, or empty slots' saveSlotsStates get contaminated.
            if !unsafe { profile_slot_fingerprint(s).0 } {
                continue;
            }
            let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s)) }.unwrap_or(0);
            let r_valid = valid(r)
                && unsafe { safe_read_usize(r) }.unwrap_or(0)
                    == er_game_base::mem::game_data_addr(
                        base,
                        TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                        "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                    );
            let _ = unsafe { mark(summary, s) };
            if r_valid {
                let _ = unsafe { kick_target_profile_slot(base, summary, r, s) };
            }
            marked += 1;
        }
        // Tripwire: non-target renderers holding a live model. Expected 0.
        let mut foreign = 0usize;
        for s in 0..TITLE_PROFILE_SLOT_COUNT as i32 {
            if s == target_slot {
                continue;
            }
            let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s)) }.unwrap_or(0);
            if valid(r)
                && unsafe { safe_read_usize(r) }.unwrap_or(0)
                    == er_game_base::mem::game_data_addr(
                        base,
                        TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                        "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                    )
                && unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0)
                    != 0
            {
                foreign += 1;
            }
        }
        PROFILE_FOREIGN_MODELS_MAX.fetch_max(foreign, Ordering::SeqCst);
        if log_this {
            append_autoload_debug(format_args!(
                "force-profile-render: build cycle (counter={counter}) feed_window={feed_window} -- marked {marked} real slot(s) + per-slot kicked (summary=0x{summary:x} foreign_models={foreign})"
            ));
        }
    }
    // Re-dump ~80 ticks into each 240-tick cycle; each cycle overwrites the per-slot files.
    if counter % 240 == 80 {
        PROFILE_SLOT_DUMP_MASK.store(0, Ordering::SeqCst);
    }
    // Override each live renderer's orbit camera every tick, so a refresh that re-runs the engine
    // camera setup cannot win.
    if portrait_real_pixels_enabled() {
        for s in 0..TITLE_PROFILE_SLOT_COUNT as i32 {
            let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s)) }.unwrap_or(0);
            if valid(r)
                && unsafe { safe_read_usize(r) }.unwrap_or(0)
                    == er_game_base::mem::game_data_addr(
                        base,
                        TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                        "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                    )
            {
                unsafe { apply_profile_camera_override(base, r, s) };
            }
        }
    }
    // Pre-record the target renderer as the teardown spare once its model is built, so the loading
    // portrait survives Continue.
    for s in 0..TITLE_PROFILE_SLOT_COUNT as i32 {
        let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s)) }.unwrap_or(0);
        if valid(r)
            && unsafe { safe_read_usize(r) }.unwrap_or(0)
                == er_game_base::mem::game_data_addr(
                    base,
                    TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                    "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                )
        {
            let target = portrait_target_slot();
            if s == target
                && PROFILE_SPARE_CANDIDATE.load(Ordering::SeqCst) == 0
                && unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                    .map(valid)
                    .unwrap_or(false)
            {
                PROFILE_SPARE_CANDIDATE.store(r, Ordering::SeqCst);
                let model =
                    unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0);
                PROFILE_SPARE_CANDIDATE_MODEL.store(model, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "loading-portrait: pre-recorded spare candidate renderer=0x{r:x} slot={s} model_ins=0x{model:x} (loading-screen-owned renderer)"
                ));
            }
        }
    }
    // Once a slot's model (+0x778) has built, read back its color offscreen RT and dump it to
    // portrait-capture-slot{N}.bin once per cycle.
    if portrait_real_pixels_enabled() {
        for s in 0..10i32 {
            let bit = 1usize << s;
            if PROFILE_SLOT_DUMP_MASK.load(Ordering::SeqCst) & bit != 0 {
                continue;
            }
            let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s)) }.unwrap_or(0);
            if !valid(r)
                || unsafe { safe_read_usize(r) }.unwrap_or(0)
                    != er_game_base::mem::game_data_addr(
                        base,
                        TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                        "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                    )
            {
                continue;
            }
            let model =
                unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0);
            if !valid(model) {
                continue;
            }
            let off = unsafe {
                safe_read_usize(r + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
            }
            .unwrap_or(0);
            if !valid(off) {
                continue;
            }
            // Lighting residency oracle: envObj = renderer+0x760; *(envObj) is the registered IBL
            // env-region id, non-zero only if the GILM env map was resident when the IBL built.
            let env_obj =
                unsafe { safe_read_usize(r + PROFILE_RENDERER_ENV_REGION_OFFSET) }.unwrap_or(0);
            let ibl_region = if valid(env_obj) {
                unsafe { safe_read_usize(env_obj) }.unwrap_or(0)
            } else {
                0
            };
            if let Some((w, h, px)) = unsafe { readback_offscreen_rgba8(off) } {
                let nb = portrait_center_nonblack(w, h, &px);
                let checker = portrait_looks_like_checker(w, h, &px);
                // Bake source: the loaded slot's menu portrait goes to LOADING_BG_PORTRAIT_RGBA for the
                // now-loading forge (static TPF) and the present-overlay composite. Only a real face:
                // nonblack alone passes the magenta/white checker of an unrendered RT. With no
                // confirmed slot nothing is published.
                if portrait_loaded_slot_confirmed() == Some(s)
                    && nb
                    && !checker
                    && PROFILE_BAKE_RGBA_CAPTURED.swap(1, Ordering::SeqCst) == 0
                {
                    let _ = ibl_region;
                    dump_portrait_rgba(110, w, h, &px);
                    // Mask gate: `readback_offscreen_rgba8` reads only the color offscreen, never the
                    // depth sibling, so every texel has alpha 255 and the head would be drawn with its
                    // scene background. Keying here would duplicate the worker's color+depth pipeline on
                    // the game thread, and the worker publishes a keyed frame moments later, so an
                    // unmasked bake is refused and the one-shot un-consumed.
                    if !portrait_frame_is_masked(&px) {
                        PORTRAIT_BAKE_PUBLISH_REFUSED_UNMASKED.fetch_add(1, Ordering::SeqCst);
                        PROFILE_BAKE_RGBA_CAPTURED.store(0, Ordering::SeqCst);
                        append_autoload_debug(format_args!(
                            "loading-portrait: BAKE REFUSED slot={s} dims={w}x{h} -- colour-only readback is unmasked (alpha cut < {PORTRAIT_MIN_TRANSPARENT_PCT}%); holding for the depth-keyed worker publish"
                        ));
                    } else if note_ls_portrait_capture(w, h, &px) {
                        if let Ok(mut g) = LOADING_BG_PORTRAIT_RGBA.lock() {
                            *g = Some((w, h, px.clone()));
                        }
                        // Identity tag for every bridge write.
                        LS_PORTRAIT_PUBLISHED_SLOT.store((s + 1) as usize, Ordering::SeqCst);
                        LS_PORTRAIT_PUBLISHED_NAME_HASH
                            .store(unsafe { portrait_slot_name_hash(s) }, Ordering::SeqCst);
                        append_autoload_debug(format_args!(
                            "loading-portrait: BAKE-CAPTURED real menu portrait slot={s} dims={w}x{h} ibl_region=0x{ibl_region:x} -> LOADING_BG_PORTRAIT_RGBA (forge will bake it)"
                        ));
                    } else {
                        // Readiness gate refused a neutral or too-small transient capture.
                        PROFILE_BAKE_RGBA_CAPTURED.store(0, Ordering::SeqCst);
                    }
                }
                dump_portrait_rgba(s, w, h, &px);
                PROFILE_SLOT_DUMP_MASK.fetch_or(bit, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "profile-slot-dump: slot={s} renderer=0x{r:x} model=0x{model:x} dims={w}x{h} nonblack={} env_obj=0x{env_obj:x} ibl_region=0x{ibl_region:x}",
                    nb as u8
                ));
            }
        }
    }
}

/// Hook on the CSMenuProfModelRend teardown-all (`PROFILE_RENDERER_TEARDOWN_RVA`, 0x1409b44b0;
/// 1.16.1 dump `FUN_1409b2f00`, 1.16.2 0x1409b2db0 -- 1.16.2 0x1409b2f00 is a different function).
/// One-shot: before the original runs, save the target slot's renderer and null its table entry so
/// the original's null-guarded delete enqueue skips it, keeping the portrait renderer alive into the
/// loading screen.
pub(crate) unsafe extern "system" fn profile_renderer_teardown_spare_hook() {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    // Teardown fence: raised before any delete-enqueue below, then wait out a render-thread pump
    // caught mid-drive (one sub-ms model update+draw, so 10ms is generous; a timeout is counted, not
    // fatal). Lowered after the native teardown returns.
    PROFILE_RENDERER_TEARDOWN_FENCE.store(1, Ordering::SeqCst);
    if PROFILE_IN_OUR_DRIVE.load(Ordering::SeqCst) {
        PROFILE_TEARDOWN_FENCE_WAITS.fetch_add(1, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(10);
        // `back_off`, not a bare yield: a yield per attempt is a wineserver round trip.
        let mut attempt = 0_u64;
        while PROFILE_IN_OUR_DRIVE.load(Ordering::SeqCst) {
            if std::time::Instant::now() > deadline {
                PROFILE_TEARDOWN_FENCE_TIMEOUTS.fetch_add(1, Ordering::SeqCst);
                break;
            }
            er_game_base::wait::back_off(attempt);
            attempt += 1;
        }
    }
    // Destroy the prior window's spared renderer before sparing this one: excluded from the native
    // delete, it kept its ResMan draw task, leaking one renderer per switch until the 192-slot GX
    // command queue overflowed (0x1aee465, ~switch #4). delay_delete_enqueue_renderer is the native
    // delete path, on the game thread.
    let orphan = PROFILE_SPARE_ORPHAN.swap(0, Ordering::SeqCst);
    if orphan != 0 {
        let deleted = unsafe { delay_delete_enqueue_renderer(orphan) };
        // Released whether or not the enqueue took: either way it is no longer ours.
        ownership_release(OwnedClass::SparedRenderer);
        append_autoload_debug(format_args!(
            "loading-portrait: reclaimed prior spared renderer 0x{orphan:x} via CSDelayDeleteMan enqueued={deleted} (repeated-switch GX command-queue leak fix)"
        ));
    }
    // A stale native teardown-all after our loading-screen table was built would clear the renderer
    // table (0x143d74960; 1.16.2 DAT_143d6d8d0) mid-load and freeze the portrait. The builder's own
    // internal teardown still runs: PROFILE_LOADSCREEN_TABLE_OWNED is set only after it returns.
    if PROFILE_LOADSCREEN_TABLE_OWNED.load(Ordering::SeqCst) != 0
        && LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst) != 0
        && LOADING_SCREEN_CLOSE_SENT_HITS.load(Ordering::SeqCst) == 0
    {
        append_autoload_debug(format_args!(
            "loading-portrait: skipped stale native profile-table teardown during active LoadingScreen -- keeping loading-owned renderer alive so the portrait keeps animating"
        ));
        PROFILE_RENDERER_TEARDOWN_FENCE.store(0, Ordering::SeqCst);
        return;
    }
    // The native-continue path does not set PRODUCT_AUTOLOAD_ARMED, hence the overlay term.
    if LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst) == 0
        && (product_autoload_enabled() || portrait_overlay_enabled())
        // No spare on a switch reload: a spared renderer whose GX resource went stale across the
        // reload crashed load2 (null GX resource wrapper -> 1.16.2 FUN_141e90290 rcx=0x20 AV). The
        // native teardown frees it with the world, so reloads show no portrait until the ResMan
        // draw task is unregistered per reload.
        && !crate::gating::switch_reload_active()
        && let Ok(base) = game_module_base()
    {
        let slot = portrait_target_slot();
        // The pre-recorded candidate (captured on a model-built frame) is used only while it still
        // sits in the target slot; otherwise table[slot] with a built model.
        let candidate = PROFILE_SPARE_CANDIDATE.load(Ordering::SeqCst);
        let target_te = portrait_renderer_table_entry(base, slot);
        let candidate_in_target =
            valid(candidate) && unsafe { safe_read_usize(target_te) }.unwrap_or(0) == candidate;
        let (renderer, table, spared_slot) = if candidate_in_target {
            (candidate, target_te, slot)
        } else {
            let r = unsafe { safe_read_usize(target_te) }.unwrap_or(0);
            let model_built = valid(r)
                && unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                    .map(valid)
                    .unwrap_or(false);
            (if model_built { r } else { 0 }, target_te, slot)
        };
        if valid(renderer)
            && unsafe { safe_read_usize(renderer) }.unwrap_or(0)
                == er_game_base::mem::game_data_addr(
                    base,
                    TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                    "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                )
        {
            LOADING_BG_PORTRAIT_SPARED_RENDERER.store(renderer, Ordering::SeqCst);
            PROFILE_RENDERER_SPARE_HITS.fetch_add(1, Ordering::SeqCst);
            // Excluded from the native delete, so its destruction is ours now.
            ownership_take(OwnedClass::SparedRenderer);
            if table != 0 {
                unsafe { (table as *mut usize).write_volatile(0) };
            }
            // The post-Continue model is a different instance.
            if (0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&spared_slot) {
                let mut guard = match PROFILE_LOOKAT_SLOTS.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                if let Some(s) = guard[spared_slot as usize].as_mut() {
                    s.base_latched = false;
                }
            }
            let model_at_spare =
                unsafe { safe_read_usize(renderer + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                    .unwrap_or(0);
            append_autoload_debug(format_args!(
                "loading-portrait: SPARED slot{spared_slot} renderer=0x{renderer:x} (candidate=0x{candidate:x}) model_ins=0x{model_at_spare:x} from teardown -- drive look-at + render it post-Continue"
            ));
        }
    }
    let orig = PROFILE_RENDERER_TEARDOWN_HOOK_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn() = unsafe { std::mem::transmute(orig) };
        unsafe { f() };
    }
    // The pump's per-frame table re-read and vtable probe fail closed on the nulled entries.
    PROFILE_RENDERER_TEARDOWN_FENCE.store(0, Ordering::SeqCst);
}

/// Diagnostic + repair detour on the native profile-portrait builder (`PROFILE_RENDERER_REFRESH_RVA`,
/// 0x1409abcd0; 1.16.1 dump `FUN_1409aa7d0`, 1.16.2 0x1409aa680 -- 1.16.2 0x1409aa7d0 is a different
/// function). The builder derefs `table[slot]+0x754` with no null check for every slot whose profile
/// record exists (Ghidra, 1.16.1 dump: `FUN_140261c30(summary,slot) != 0` gates the walk, the entry
/// is never checked), and its 10-slot table setup is called only from the TitleTopDialog
/// constructor, so in-world ProfileSelect reopens run it against whatever the last teardown left
/// (the 3rd open AV'd at `[null+0x754]`). Fault-guarded and under catch_unwind:
///   1. Diag: log the table once per distinct degraded (mask, caller) pattern.
///   2. Repair: a fully empty table is rebuilt with the engine's no-arg setup
///      (`PROFILE_TABLE_BUILDER_RVA`), gated on `PROFILE_TABLE_WAS_POPULATED` (the setup AVs at the
///      boot title). A mixed table is the intentional teardown-spare state and is left alone.
///   3. Guard: if a slot is still invalid, skip the original this call (the builder retries), unless
///      the refresh's mid hook is armed to skip null slots itself.
pub(crate) unsafe extern "system" fn profile_select_table_diag_hook() {
    let chain = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Ok(base) = game_module_base() else {
            return true;
        };
        let null = TITLE_OWNER_SCAN_START_ADDRESS;
        let scan_table = |ptrs: &mut [usize; TITLE_PROFILE_SLOT_COUNT]| -> (u32, u32) {
            let mut null_mask = 0u32;
            let mut valid_mask = 0u32;
            for (s, ptr_slot) in ptrs.iter_mut().enumerate() {
                let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, s as i32)) }
                    .unwrap_or(0);
                *ptr_slot = r;
                let is_valid = r != 0
                    && r != null
                    && unsafe { safe_read_usize(r) }.unwrap_or(0)
                        == er_game_base::mem::game_data_addr(base, TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA, "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA");
                if is_valid {
                    valid_mask |= 1 << s;
                } else {
                    null_mask |= 1 << s;
                }
            }
            (valid_mask, null_mask)
        };
        let mut ptrs = [0usize; TITLE_PROFILE_SLOT_COUNT];
        let (valid_mask, mut null_mask) = scan_table(&mut ptrs);
        // The native setup allocates all 10, so any null slot, all-null included, is degraded.
        let degraded = null_mask != 0;
        let caller_rva = crate::crashlog::trace_first_game_caller_rva();
        let key =
            ((caller_rva & 0xffffff) << 20) | ((valid_mask as usize) << 10) | null_mask as usize;
        if degraded && PROFILE_SELECT_TABLE_DIAG_LAST.swap(key, Ordering::SeqCst) != key {
            append_crash_log(format_args!(
                "PROFILESELECT-TABLE-DIAG: degraded profile-renderer table before native builder (er-effects-rs-j3r) caller_rva=0x{caller_rva:x} valid_mask=0x{valid_mask:x} null_mask=0x{null_mask:x} entries=[0x{:x},0x{:x},0x{:x},0x{:x},0x{:x},0x{:x},0x{:x},0x{:x},0x{:x},0x{:x}]",
                ptrs[0], ptrs[1], ptrs[2], ptrs[3], ptrs[4], ptrs[5], ptrs[6], ptrs[7], ptrs[8],
                ptrs[9]
            ));
        } else if !degraded {
            PROFILE_SELECT_TABLE_DIAG_LAST.store(0, Ordering::SeqCst);
            // A fully valid table proves ResMan is up; latched here too so the repair is armed with
            // the loading portrait disabled.
            PROFILE_TABLE_WAS_POPULATED.store(1, Ordering::SeqCst);
        }
        if null_mask == PROFILE_TABLE_ALL_SLOTS_MASK
            && PROFILE_TABLE_WAS_POPULATED.load(Ordering::SeqCst) != 0
            && let Some(build_addr) =
                crate::gated_game_fn(PROFILE_TABLE_BUILDER_RVA, "PROFILE_TABLE_BUILDER_RVA")
        {
            let build: unsafe extern "system" fn() = unsafe { core::mem::transmute(build_addr) };
            unsafe { build() };
            let n = PROFILE_SELECT_TABLE_REPAIR_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            let (revalid_mask, renull_mask) = scan_table(&mut ptrs);
            null_mask = renull_mask;
            append_crash_log(format_args!(
                "PROFILESELECT-TABLE-REPAIR #{n}: fully-empty renderer table at native builder entry -> re-ran native table setup 0x{:x}; post-repair valid_mask=0x{revalid_mask:x} null_mask=0x{renull_mask:x} (er-effects-rs-j3r)",
                build_addr
            ));
            append_autoload_debug(format_args!(
                "profileselect-table-repair #{n}: rebuilt empty 10-slot renderer table via native setup before the native builder walked it; post-repair valid_mask=0x{revalid_mask:x} (er-effects-rs-j3r)"
            ));
        }
        // The mid hook inside the refresh skips each null slot at its first read, so with it armed
        // the valid slots keep their portrait requests instead of losing the whole call.
        if null_mask != 0 && er_quit_menu_core::profile_table_mid_hook::profile_table_mid_hook_armed()
        {
            return true;
        }
        if null_mask != 0 {
            let n = PROFILE_SELECT_TABLE_GUARD_SKIP_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            let skip_key = ((caller_rva & 0xffffff) << 10) | null_mask as usize;
            if PROFILE_SELECT_TABLE_GUARD_SKIP_LAST.swap(skip_key, Ordering::SeqCst) != skip_key {
                append_crash_log(format_args!(
                    "PROFILESELECT-TABLE-GUARD SKIP #{n}: null/invalid renderer slots remain (null_mask=0x{null_mask:x}) -- skipping the native builder this call so it cannot AV at [null+0x754] (er-effects-rs-j3r)"
                ));
            }
            return false;
        }
        true
    }))
    // A panicked diagnostic keeps the pre-hook behavior: chain the original.
    .unwrap_or(true);
    if !chain {
        return;
    }
    let orig = PROFILE_SELECT_TABLE_DIAG_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return;
    }
    let f: unsafe extern "system" fn() = unsafe { std::mem::transmute(orig) };
    unsafe { f() };
}

#[cfg(test)]
mod portrait_target_pending_tests {
    use super::*;

    #[test]
    fn selected_slot_survives_transient_idle_phase_until_deserialize() {
        assert!(incoming_portrait_slot_pending(
            SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE,
            2,
            0
        ));
    }

    #[test]
    fn completed_selection_no_longer_overrides_resident_slot() {
        assert!(!incoming_portrait_slot_pending(
            SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE,
            2,
            1
        ));
    }
}
