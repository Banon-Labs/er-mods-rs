use crate::prelude::*;
use er_game_base::fnv1a::{fnv1a64, fnv1a64_mix};

/// Read the GX render-pass queue head/tail without popping: whether a pass is queued this frame,
/// the precondition the offscreen draw checks via 0x1419e8d90. g_GxDrawContext may be a pointer
/// global or the struct itself, so both are tried.
///
/// # Safety
///
/// `base` must be the running `eldenring.exe` image base; a wrong one only yields meaningless
/// telemetry, since every read is guarded and nothing is written.
pub unsafe fn profile_gx_queue_sample(base: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let global =
        er_game_base::mem::game_data_addr(base, GX_DRAW_CONTEXT_RVA, "GX_DRAW_CONTEXT_RVA");
    let readable = |c: usize| {
        valid(c)
            && unsafe { safe_read_usize(c + GX_DRAW_CONTEXT_QUEUE_HEAD_OFFSET) }.is_some()
            && unsafe { safe_read_usize(c + GX_DRAW_CONTEXT_QUEUE_TAIL_OFFSET) }.is_some()
    };
    // Primary: g_GxDrawContext holds the context pointer (the game passes it directly as the ctx base).
    let mut ctx = unsafe { safe_read_usize(global) }.unwrap_or(0);
    if !readable(ctx) {
        ctx = global; // fallback: the global is the context struct
    }
    if !readable(ctx) {
        return;
    }
    let head = unsafe { safe_read_usize(ctx + GX_DRAW_CONTEXT_QUEUE_HEAD_OFFSET) }.unwrap_or(0);
    let tail = unsafe { safe_read_usize(ctx + GX_DRAW_CONTEXT_QUEUE_TAIL_OFFSET) }.unwrap_or(0);
    PROFILE_GX_QUEUE_SAMPLES.fetch_add(1, Ordering::SeqCst);
    if head != tail {
        PROFILE_GX_QUEUE_NONEMPTY.fetch_add(1, Ordering::SeqCst);
    }
    // GX subcontext pool free depth = (top - floor) / 8; a min > 0 over the loading screen means the
    // pop never fails.
    let floor = unsafe { safe_read_usize(ctx + GX_DRAW_CONTEXT_POOL_FLOOR_OFFSET) }.unwrap_or(0);
    let top = unsafe { safe_read_usize(ctx + GX_DRAW_CONTEXT_POOL_TOP_OFFSET) }.unwrap_or(0);
    if floor != 0 && top >= floor {
        let free = (top - floor) / 8;
        PROFILE_GX_POOL_FREE_LAST.store(free, Ordering::SeqCst);
        // monotonic min (CAS loop; only ever lowers)
        let mut cur = PROFILE_GX_POOL_FREE_MIN.load(Ordering::SeqCst);
        while free < cur {
            match PROFILE_GX_POOL_FREE_MIN.compare_exchange(
                cur,
                free,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(observed) => cur = observed,
            }
        }
    }
    let mask = unsafe { safe_read_usize(ctx + GX_DRAW_CONTEXT_POOL_USED_MASK_OFFSET) }.unwrap_or(0)
        & 0xffff_ffff;
    if mask != 0 {
        PROFILE_GX_POOL_USED_MASK.store(mask, Ordering::SeqCst);
    }
}

/// Pixel oracle sample: read back the RT of the first slot with a live model (the engine keeps about
/// one menu model built at a time) and record nonblack and whether its hash changed since the last
/// same-slot sample. No readback without a live model. Read-only.
///
/// # Safety
///
/// `base` must be the running `eldenring.exe` image base (a wrong one matches nothing). The
/// readback ends in a `QueryInterface` that faults uncatchably on a freed object, so call only from
/// the render thread during the loading screen, not across teardown.
pub unsafe fn profile_lookat_rt_sample(base: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let mut chosen = usize::MAX;
    let mut off = 0usize;
    // The spared renderer first: it is not in the menu table. Sample index 10 keeps it its own
    // stream for the "changed" gate.
    let spared = LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst);
    if valid(spared)
        && unsafe { safe_read_usize(spared) }.unwrap_or(0)
            == er_game_base::mem::game_data_addr(
                base,
                TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
            )
    {
        let model =
            unsafe { safe_read_usize(spared + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0);
        if valid(model) {
            PROFILE_SPARED_MODEL_OK.fetch_add(1, Ordering::SeqCst);
            let o = unsafe {
                safe_read_usize(spared + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
            }
            .unwrap_or(0);
            if valid(o) {
                chosen = TITLE_PROFILE_SLOT_COUNT; // dedicated "spared" stream index
                off = o;
            }
        }
    }
    for s in (chosen == usize::MAX)
        .then_some(0..TITLE_PROFILE_SLOT_COUNT)
        .into_iter()
        .flatten()
    {
        let r =
            unsafe { safe_read_usize(portrait_renderer_table_entry(base, s as i32)) }.unwrap_or(0);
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
        // model present?
        if !valid(unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0)) {
            continue;
        }
        let o = unsafe {
            safe_read_usize(r + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
        }
        .unwrap_or(0);
        if valid(o) {
            chosen = s;
            off = o;
            break;
        }
    }
    if chosen == usize::MAX {
        return; // no live model this frame -> no readback cost
    }
    let Some((w, h, px)) = (unsafe { readback_offscreen_rgba8(off) }) else {
        return;
    };
    PROFILE_LOOKAT_RT_SAMPLES.fetch_add(1, Ordering::SeqCst);
    if portrait_center_nonblack(w, h, &px) {
        PROFILE_LOOKAT_RT_NONBLACK.fetch_add(1, Ordering::SeqCst);
    }
    // rgb_max > 0 with alpha_max == 0 is content GFx composites as fully transparent.
    {
        let (wq, hq) = (w as usize, h as usize);
        if wq > 0 && hq > 0 && px.len() >= wq * hq * 4 {
            let (cx, cy) = (wq / 2, hq / 2);
            let (x0, x1) = (cx.saturating_sub(32), (cx + 32).min(wq));
            let (y0, y1) = (cy.saturating_sub(32), (cy + 32).min(hq));
            let (mut rgb_max, mut a_max) = (0u8, 0u8);
            for y in y0..y1 {
                for x in x0..x1 {
                    let idx = (y * wq + x) * 4;
                    rgb_max = rgb_max.max(px[idx]).max(px[idx + 1]).max(px[idx + 2]);
                    a_max = a_max.max(px[idx + 3]);
                }
            }
            PROFILE_LOOKAT_RT_RGB_MAX.store(rgb_max as usize, Ordering::SeqCst);
            PROFILE_LOOKAT_RT_ALPHA_MAX.store(a_max as usize, Ordering::SeqCst);
            // One-shot dump (slot 100) of the content RT on a frame where it has content.
            if rgb_max > 24 && PROFILE_RT_CONTENT_DUMPED.swap(1, Ordering::SeqCst) == 0 {
                dump_portrait_rgba(100, w, h, &px);
            }
        }
    }
    // Cheap strided FNV-1a hash of the RT to detect frame-to-frame content change without storing pixels.
    let mut hash = fnv1a64(b"");
    let step = (px.len() / 4096).max(1);
    let mut i = 0;
    while i < px.len() {
        hash = fnv1a64_mix(hash, u64::from(px[i]));
        i += step;
    }
    let h32 = (hash as usize) & 0xffff_ffff;
    let last_slot = PROFILE_LOOKAT_RT_LASTSLOT.swap(chosen, Ordering::SeqCst);
    let last_hash = PROFILE_LOOKAT_RT_LASTHASH.swap(h32, Ordering::SeqCst);
    // Motion counts only between consecutive samples of the same slot.
    if last_slot == chosen && h32 != last_hash {
        PROFILE_LOOKAT_RT_CHANGED.fetch_add(1, Ordering::SeqCst);
    }
}

/// Walk the look-at resolution chain for probe slot 0 and bump the per-stage validity counters, so
/// the sweep log shows which deref drops. Read-only.
unsafe fn profile_lookat_stage_probe(base: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    PROFILE_LOOKAT_STAGE_OK[7].fetch_add(1, Ordering::SeqCst); // frames probed
    let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, 0)) }.unwrap_or(0);
    if !valid(r)
        || unsafe { safe_read_usize(r) }.unwrap_or(0)
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
            )
    {
        return;
    }
    PROFILE_LOOKAT_STAGE_OK[0].fetch_add(1, Ordering::SeqCst);
    let model = unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0);
    if valid(model) {
        PROFILE_LOOKAT_STAGE_OK[1].fetch_add(1, Ordering::SeqCst);
    }
    let x = unsafe { safe_read_usize(r + PROFILE_LOOKAT_ANIM_LOCATION_OFFSET) }.unwrap_or(0);
    if !valid(x) {
        return;
    }
    PROFILE_LOOKAT_STAGE_OK[2].fetch_add(1, Ordering::SeqCst);
    let importer = unsafe { safe_read_usize(x + PROFILE_LOOKAT_IMPORTER_OFFSET) }.unwrap_or(0);
    if !valid(importer) {
        return;
    }
    PROFILE_LOOKAT_STAGE_OK[3].fetch_add(1, Ordering::SeqCst);
    let holder = importer + PROFILE_LOOKAT_POSEHOLDER_OFFSET;
    let skel = unsafe { safe_read_usize(holder + POSEHOLDER_SKELETON_OFFSET) }.unwrap_or(0);
    if !valid(skel) {
        return;
    }
    PROFILE_LOOKAT_STAGE_OK[4].fetch_add(1, Ordering::SeqCst);
    let local = unsafe { safe_read_usize(holder + POSEHOLDER_LOCAL_BONE_DATA_OFFSET) }.unwrap_or(0);
    if valid(local) {
        PROFILE_LOOKAT_STAGE_OK[5].fetch_add(1, Ordering::SeqCst);
    }
    let count = unsafe { safe_read_i32(skel + HKA_SKELETON_BONES_SIZE_OFFSET) }.unwrap_or(0);
    if count > 0 && count as usize <= LOOKAT_MAX_BONES {
        PROFILE_LOOKAT_STAGE_OK[6].fetch_add(1, Ordering::SeqCst);
    }
}

/// Draw-phase sweep diagnostic, from a FrameBegin task: re-reads the phase selector file into
/// `PROFILE_LOOKAT_SELECTED_PHASE` and logs each phase's per-frame tick count. No-op unless look-at
/// is on.
pub fn profile_lookat_phase_diag_tick() {
    if !portrait_overlay_enabled() {
        return;
    }
    if let Ok(base) = game_module_base() {
        unsafe { profile_lookat_stage_probe(base) };
    }
    let n = PROFILE_LOOKAT_PHASE_DIAG_COUNTER.fetch_add(1, Ordering::SeqCst);
    if n.is_multiple_of(60) {
        // A single integer in er-quickload-lookat-phase.txt picks the active draw phase.
        let path = game_directory_path()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("er-quickload-lookat-phase.txt");
        if let Ok(s) = std::fs::read_to_string(&path)
            && let Ok(idx) = s.trim().parse::<usize>()
            && idx < LOOKAT_DRAW_PHASE_COUNT
        {
            PROFILE_LOOKAT_SELECTED_PHASE.store(idx, Ordering::SeqCst);
        }
        PROFILE_LOOKAT_SELFTEST_ON.store(false, Ordering::SeqCst);
    }
    if n.is_multiple_of(240) {
        let ticks: Vec<String> = (0..LOOKAT_DRAW_PHASE_COUNT)
            .map(|i| {
                format!(
                    "{}={}",
                    LOOKAT_DRAW_PHASE_NAMES[i],
                    PROFILE_LOOKAT_PHASE_TICKS[i].load(Ordering::SeqCst)
                )
            })
            .collect();
        let stages: Vec<String> = (0..PROFILE_LOOKAT_STAGE_COUNT)
            .map(|i| {
                format!(
                    "{}={}",
                    PROFILE_LOOKAT_STAGE_NAMES[i],
                    PROFILE_LOOKAT_STAGE_OK[i].load(Ordering::SeqCst)
                )
            })
            .collect();
        append_autoload_debug(format_args!(
            "lookat-phase-sweep: frame_begin={n} selected={}({}) selftest={} nowload={} loadbuilds={} render_drives={} hook_hits={} gx[samples={} nonempty={}] gxpool[free_min={} free_last={} N(maskpop)={}] rt[samples={} nonblack={} changed={}] readback[some={} checker={}] modeldraws={} spared[ptr=0x{:x} model_ok={} hits={}] stage0[{}] phase_ticks[{}]",
            PROFILE_LOOKAT_SELECTED_PHASE.load(Ordering::SeqCst),
            LOOKAT_DRAW_PHASE_NAMES[PROFILE_LOOKAT_SELECTED_PHASE.load(Ordering::SeqCst)],
            PROFILE_LOOKAT_SELFTEST_ON.load(Ordering::SeqCst) as u8,
            game_module_base()
                .map(|b| unsafe { now_loading_active(b) } as u8)
                .unwrap_or(0),
            PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RENDER_DRIVES.load(Ordering::SeqCst),
            PROFILE_LOOKAT_HOOK_HITS.load(Ordering::SeqCst),
            PROFILE_GX_QUEUE_SAMPLES.load(Ordering::SeqCst),
            PROFILE_GX_QUEUE_NONEMPTY.load(Ordering::SeqCst),
            {
                let m = PROFILE_GX_POOL_FREE_MIN.load(Ordering::SeqCst);
                if m == usize::MAX { -1i64 } else { m as i64 }
            },
            PROFILE_GX_POOL_FREE_LAST.load(Ordering::SeqCst),
            (PROFILE_GX_POOL_USED_MASK.load(Ordering::SeqCst) as u32).count_ones(),
            PROFILE_LOOKAT_RT_SAMPLES.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RT_NONBLACK.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RT_CHANGED.load(Ordering::SeqCst),
            PROFILE_READBACK_SOME.load(Ordering::SeqCst),
            PROFILE_READBACK_CHECKER.load(Ordering::SeqCst),
            PROFILE_PERFRAME_MODEL_DRAWS.load(Ordering::SeqCst),
            LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst),
            PROFILE_SPARED_MODEL_OK.load(Ordering::SeqCst),
            PROFILE_PERFRAME_HOOK_HITS.load(Ordering::SeqCst),
            stages.join(" "),
            ticks.join(" ")
        ));
    }
    // The now-loading window after the spare is ~2s on a fast load, so sweep every 20 ticks once a
    // renderer is spared.
    if LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst) != 0 && n.is_multiple_of(20) {
        let spared_ptr = LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst);
        // Zeroed field (renderer detached) vs intact field over a freed model.
        let model_raw =
            unsafe { safe_read_usize(spared_ptr + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0);
        // Liveness of the model captured at record time: its vtable, or 0 when unmapped.
        let cap_model = PROFILE_SPARE_CANDIDATE_MODEL.load(Ordering::SeqCst);
        let cap_vt = unsafe { safe_read_usize(cap_model) }.unwrap_or(0);
        // built[r] = table slots holding a valid CSMenuProfModelRend, built[m] = those with a live
        // model_ins: whether our own builder's renderers latch models.
        let null = TITLE_OWNER_SCAN_START_ADDRESS;
        let (mut built_r, mut built_m) = (0u32, 0u32);
        if let Ok(b) = game_module_base() {
            // Resolved through the build check, not a raw `b + <RVA>`.
            let want_vt = er_game_base::mem::game_data_addr(
                b,
                TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
            );
            for s in 0..TITLE_PROFILE_SLOT_COUNT as i32 {
                let r =
                    unsafe { safe_read_usize(portrait_renderer_table_entry(b, s)) }.unwrap_or(0);
                if want_vt != 0
                    && r != 0
                    && r != null
                    && unsafe { safe_read_usize(r) }.unwrap_or(0) == want_vt
                {
                    built_r += 1;
                    let m = unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                        .unwrap_or(0);
                    if m != 0 && m != null {
                        built_m += 1;
                    }
                }
            }
        }
        // Walk renderer -> +0xa8 (CSEzOffscreenRend) -> +0x10 (CSRuntimeTexResCap) -> +GX
        // (CSGxTexture), the texture the forge re-bind should publish, and compare it with the bound
        // container's first TexResCap GX.
        let (mut ch_r, mut ch_off, mut ch_trc, mut ch_gx, bound_gx) =
            (0usize, 0usize, 0usize, 0usize, 0usize);
        if let Ok(b) = game_module_base() {
            let slot = portrait_loaded_slot();
            let r = unsafe { safe_read_usize(portrait_renderer_table_entry(b, slot)) }.unwrap_or(0);
            if r != 0 && r != null {
                ch_r = r;
                ch_off = unsafe {
                    safe_read_usize(r + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
                }
                .unwrap_or(0);
                if ch_off != 0 && ch_off != null {
                    ch_trc = unsafe {
                        safe_read_usize(
                            ch_off + TITLE_CUSTOM_COVER_PROFILE_OFFSCREEN_TEX_RESCAP_OFFSET,
                        )
                    }
                    .unwrap_or(0);
                    if ch_trc != 0 && ch_trc != null {
                        ch_gx = unsafe {
                            safe_read_usize(
                                ch_trc + TITLE_CUSTOM_COVER_TEX_RESCAP_GX_TEXTURE_OFFSET,
                            )
                        }
                        .unwrap_or(0);
                    }
                }
            }
        }
        append_autoload_debug(format_args!(
            "loading-portrait-chain: built_slot_r=0x{ch_r:x} off=0x{ch_off:x} trc=0x{ch_trc:x} chain_gx=0x{ch_gx:x} | bound_gx=0x{bound_gx:x} copies={} rt[rgb_max={} alpha_max={}]",
            PROFILE_RT_SRV_COPIES.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RT_RGB_MAX.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RT_ALPHA_MAX.load(Ordering::SeqCst),
        ));
        append_autoload_debug(format_args!(
            "lookat-pump-blocks: draws={} r_bad={} vt_bad={} off_bad={} off_resource_bad={} multi={}",
            PROFILE_PERFRAME_MODEL_DRAWS.load(Ordering::SeqCst),
            PORTRAIT_PUMP_BLOCK_R.load(Ordering::SeqCst),
            PORTRAIT_PUMP_BLOCK_VTABLE.load(Ordering::SeqCst),
            PORTRAIT_PUMP_BLOCK_OFF.load(Ordering::SeqCst),
            PORTRAIT_PUMP_BLOCK_OFF_RESOURCE.load(Ordering::SeqCst),
            PORTRAIT_PUMP_BLOCK_MULTI.load(Ordering::SeqCst),
        ));
        append_autoload_debug(format_args!(
            "lookat-spared-sweep: frame={n} nowload={} loadbuilds={} built[r={built_r} m={built_m}] model_raw=0x{model_raw:x} cap_model=0x{cap_model:x} cap_vt=0x{cap_vt:x} spared[ptr=0x{:x} model_ok={} hits={}] rt[samples={} nonblack={} changed={}]",
            game_module_base()
                .map(|b| unsafe { now_loading_active(b) } as u8)
                .unwrap_or(0),
            PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst),
            LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst),
            PROFILE_SPARED_MODEL_OK.load(Ordering::SeqCst),
            PROFILE_PERFRAME_HOOK_HITS.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RT_SAMPLES.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RT_NONBLACK.load(Ordering::SeqCst),
            PROFILE_LOOKAT_RT_CHANGED.load(Ordering::SeqCst),
        ));
    }
}

/// One candidate draw-phase task tick (one registration per phase index). Bumps that phase's tick
/// counter, and draws only when it is the selected phase, so exactly one phase draws per frame.
///
/// # Safety
///
/// Same contract as `profile_lookat_realtime_draw_tick`, which it forwards to. `phase_index` is
/// bounds-checked.
pub unsafe fn profile_lookat_phase_draw_tick(phase_index: usize, task_data: &FD4TaskData) {
    if phase_index < LOOKAT_DRAW_PHASE_COUNT {
        PROFILE_LOOKAT_PHASE_TICKS[phase_index].fetch_add(1, Ordering::SeqCst);
    }
    if PROFILE_LOOKAT_SELECTED_PHASE.load(Ordering::SeqCst) != phase_index {
        return;
    }
    if let Ok(base) = game_module_base() {
        // Idle only during gameplay, so every later loading screen re-engages.
        if unsafe { portrait_pipeline_idle_in_gameplay(base) } {
            return;
        }
        unsafe { profile_lookat_realtime_draw_tick(base, task_data) };
    }
}

/// Detour on the per-frame per-model push task (0x140bbc2c0). For our profile renderers it writes the
/// Head/Neck/Spine2 pose into the importer PoseHolder before the original, whose submodel
/// propagation (0x1409eb100) copies it into every submodel's modelSpaceBoneData, which the GPU
/// skins from, with the engine's own `frame` arg.
///
/// # Safety
///
/// MinHook detour; only the patched call site may enter it. `PROFILE_PERFRAME_HOOK_ORIG` must hold
/// this detour's trampoline. `renderer` is acted on only after its vtable matches; `frame` is kept
/// for our re-drives and is valid only for the frame it came with.
pub unsafe extern "system" fn per_frame_push_hook(renderer: usize, frame: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // Count draw-task executions for the renderer the build-import refresh watches, before any
    // gate: the proof the offscreen was redrawn after a rebuild (ResMan under-schedules the task).
    if renderer != 0
        && renderer
            == er_telemetry_core::counters::BUILD_URL_PORTRAIT_TARGET_RENDERER
                .load(Ordering::SeqCst)
    {
        er_telemetry_core::counters::BUILD_URL_PORTRAIT_DRAW_TASK_CALLS
            .fetch_add(1, Ordering::SeqCst);
    }
    // The same for the System>Quit panel's `CS::CSMenuFaceModelRend`, which derives from
    // `CSMenuAsmModelRend` and so reaches this function detour; both windows can be open at once.
    if renderer != 0
        && renderer
            == er_telemetry_core::counters::BUILD_URL_QUIT_FACE_TARGET_RENDERER
                .load(Ordering::SeqCst)
    {
        er_telemetry_core::counters::BUILD_URL_QUIT_FACE_DRAW_TASK_CALLS
            .fetch_add(1, Ordering::SeqCst);
    }
    // Capture the engine's own `frame` (not on our re-drives): our task_data routes to the wrong pass.
    if !PROFILE_IN_OUR_DRIVE.load(Ordering::SeqCst) && frame != 0 && frame != null {
        PROFILE_DRAW_TASK_CTX.store(frame, Ordering::SeqCst);
        if PROFILE_DRAW_TASK_CTX_LOGGED.fetch_add(1, Ordering::SeqCst) < 3 {
            let dt = unsafe { safe_read_usize(frame + 8) }.unwrap_or(0);
            append_autoload_debug(format_args!(
                "draw-task-ctx: engine called draw task with frame=0x{frame:x} *(frame+8)=0x{dt:x} (delta-time bits) renderer=0x{renderer:x}"
            ));
        }
    }
    if portrait_overlay_enabled()
        && renderer != 0
        && renderer != null
        && let Ok(base) = game_module_base()
    {
        let vt_ok = unsafe { safe_read_usize(renderer) }.unwrap_or(0)
            == er_game_base::mem::game_data_addr(
                base,
                TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
            );
        if vt_ok {
            // Renderer -> slot (look-at state is cached per slot).
            let mut slot = usize::MAX;
            for s in 0..TITLE_PROFILE_SLOT_COUNT {
                if unsafe { safe_read_usize(portrait_renderer_table_entry(base, s as i32)) }
                    .unwrap_or(0)
                    == renderer
                {
                    slot = s;
                    break;
                }
            }
            // The spared renderer is not in the torn-down table: use its autoload slot.
            if slot == usize::MAX
                && renderer == LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst)
            {
                let own = portrait_loaded_slot();
                if (0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&own) {
                    slot = own as usize;
                }
            }
            if slot != usize::MAX
                && let Some(holder) = unsafe { profile_pose_holder(renderer) }
            {
                let yaw = f32::from_bits(PROFILE_LOOKAT_YAW_BITS.load(Ordering::SeqCst) as u32);
                let pitch = f32::from_bits(PROFILE_LOOKAT_PITCH_BITS.load(Ordering::SeqCst) as u32);
                if unsafe { lookat_apply_realtime(holder, slot, yaw, pitch) } {
                    PROFILE_PERFRAME_HOOK_HITS.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
    }
    let orig = PROFILE_PERFRAME_HOOK_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize, usize) = unsafe { core::mem::transmute(orig) };
        unsafe { f(renderer, frame) };
    }
}

pub fn install_per_frame_push_hook() {
    if PROFILE_PERFRAME_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "perframe-push-hook: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    // Unresolved, so `MhHook::new` owns the single build and detour-allowlist check.
    let Ok(target) = game_rva_for_hook(PROFILE_PER_FRAME_PUSH_RVA as u32) else {
        return;
    };
    match unsafe { MhHook::new(target as *mut c_void, per_frame_push_hook as *mut c_void) } {
        Ok(hook) => {
            PROFILE_PERFRAME_HOOK_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if unsafe { hook.queue_enable() }.is_err() {
                append_autoload_debug(format_args!(
                    "perframe-push-hook: queue_enable failed for 0x{target:x}"
                ));
                return;
            }
            // Dropping the handle does not uninstall: `MhHook` has no `Drop`.
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "perframe-push-hook: MhHook::new failed: {status:?}"
            ));
            return;
        }
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => append_autoload_debug(format_args!(
            "perframe-push-hook: installed on per-frame push 0x{target:x} (submodel pose propagation)"
        )),
        status => append_autoload_debug(format_args!(
            "perframe-push-hook: MH_ApplyQueued failed: {status:?}"
        )),
    }
}

/// Rotate a vector by an `(x,y,z,w)` quaternion.
fn quat_rotate_vec3(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let [vx, vy, vz] = v;
    let tx = 2.0 * (y * vz - z * vy);
    let ty = 2.0 * (z * vx - x * vz);
    let tz = 2.0 * (x * vy - y * vx);
    [
        vx + w * tx + (y * tz - z * ty),
        vy + w * ty + (z * tx - x * tz),
        vz + w * tz + (x * ty - y * tx),
    ]
}

/// Read the model transform's horizontal facing yaw from the `CSMenuAsmModelRend` row-major matrix at
/// `renderer+0x900`. The model's face is its local `-Z`; the matrix stores basis vectors by column, so the
/// Z axis lives at row0.z/row1.z/row2.z. Identity -> face direction `(0,0,-1)` -> yaw 0.
unsafe fn profile_model_matrix_facing_yaw(renderer: usize) -> Option<f32> {
    let read_f32 = |off: usize| -> Option<f32> {
        unsafe { safe_read_i32(renderer + off) }.map(|b| f32::from_bits(b as u32))
    };
    let zx = read_f32(PROFILE_RENDERER_MODEL_MATRIX_OFFSET + 0x8)?;
    let zz = read_f32(PROFILE_RENDERER_MODEL_MATRIX_OFFSET + 0x28)?;
    if !(zx.is_finite() && zz.is_finite()) {
        return None;
    }
    if zx * zx + zz * zz < 0.0001 {
        return None;
    }
    Some(zx.atan2(zz))
}

unsafe fn resolve_head_bone_index(skel: usize, count: usize) -> Option<usize> {
    let bones = unsafe { safe_read_usize(skel + HKA_SKELETON_BONES_DATA_OFFSET) }.unwrap_or(0);
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if bones == 0 || bones == null {
        return None;
    }
    for i in 0..count.min(LOOKAT_MAX_BONES) {
        let name_ptr =
            unsafe { safe_read_usize(bones + i * HKA_BONE_STRIDE + HKA_BONE_NAME_OFFSET) }?
                & !1usize;
        let Some(name) = (unsafe { read_bone_name(name_ptr) }) else {
            continue;
        };
        if name.eq_ignore_ascii_case(LOOKAT_BONE_HEAD) {
            return Some(i);
        }
    }
    None
}

/// Prefer the live Head bone's model-space quaternion when the model has already built: it captures the
/// actual face direction of the rendered pose (including any native idle/root orientation). Fall back to
/// the renderer model matrix while the skeleton is not live yet.
unsafe fn profile_model_facing_yaw(renderer: usize) -> Option<f32> {
    let holder = unsafe { profile_pose_holder(renderer) }?;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let skel = unsafe { safe_read_usize(holder + POSEHOLDER_SKELETON_OFFSET) }.unwrap_or(0);
    if !valid(skel) {
        return unsafe { profile_model_matrix_facing_yaw(renderer) };
    }
    let count = unsafe { safe_read_i32(skel + HKA_SKELETON_BONES_SIZE_OFFSET) }.unwrap_or(0);
    if count <= 0 || count as usize > LOOKAT_MAX_BONES {
        return unsafe { profile_model_matrix_facing_yaw(renderer) };
    }
    let head = match unsafe { resolve_head_bone_index(skel, count as usize) } {
        Some(idx) => idx,
        None => return unsafe { profile_model_matrix_facing_yaw(renderer) },
    };
    let model = unsafe { safe_read_usize(holder + POSEHOLDER_MODEL_BONE_DATA_OFFSET) }.unwrap_or(0);
    if !valid(model) {
        return unsafe { profile_model_matrix_facing_yaw(renderer) };
    }
    let Some(mut q) = (unsafe { read_quat(model + head * BONE_DATA_STRIDE + BONE_DATA_Q_OFFSET) })
    else {
        return unsafe { profile_model_matrix_facing_yaw(renderer) };
    };
    let len2 = q.iter().map(|v| v * v).sum::<f32>();
    if !(len2.is_finite() && len2 > 0.0001) {
        return unsafe { profile_model_matrix_facing_yaw(renderer) };
    }
    let inv_len = len2.sqrt().recip();
    for v in &mut q {
        *v *= inv_len;
    }
    // c0000 faces local -Z (identity + yaw 0 is front-on). The orbit yaw's target->camera vector is
    // `(-sin(yaw), 0, -cos(yaw))`.
    let face = quat_rotate_vec3(q, [0.0, 0.0, -1.0]);
    let xz2 = face[0] * face[0] + face[2] * face[2];
    if !(xz2.is_finite() && xz2 > 0.0001) {
        return unsafe { profile_model_matrix_facing_yaw(renderer) };
    }
    Some((-face[0]).atan2(-face[2]))
}

unsafe fn latched_profile_model_facing_yaw(renderer: usize, idx: usize) -> f32 {
    if idx >= TITLE_PROFILE_SLOT_COUNT {
        return 0.0;
    }
    {
        let guard = match PROFILE_CAM_FACE_YAW.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if let Some(yaw) = guard[idx] {
            return yaw;
        }
    }
    let Some(yaw) = (unsafe { profile_model_facing_yaw(renderer) }) else {
        return 0.0;
    };
    if !yaw.is_finite() {
        return 0.0;
    }
    let mut guard = match PROFILE_CAM_FACE_YAW.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let yaw = *guard[idx].get_or_insert(yaw);
    PROFILE_CAM_FACE_YAW_LATCHED_MASK.fetch_or(1usize << idx, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "profile-camera: latched model-facing yaw slot={idx} yaw_rad={yaw:.4}"
    ));
    yaw
}

/// Override one profile renderer's orbit camera. Replicates the tail of the engine's camera routine
/// `0x140bbfca0` without its `MenuOffscrRendParam` read: latch the engine baseline once, write the
/// orbit fields from `baseline + offsets`, rebuild the view matrix with the engine builder, copy it
/// into the renderer's matrix slot, and push the CSPersCam into the offscreen render. Re-applied
/// every tick so a re-run of the engine setup cannot win. Returns true once pushed.
///
/// # Safety
///
/// Writes the renderer's camera fields and calls three `base + RVA` game functions. The caller
/// guarantees `base` is the running 2.7.2.0 image base, `renderer` is a vtable-validated live
/// `CSMenuProfModelRend` (not re-checked here), and the call is on the render thread. `slot` is
/// range-checked.
pub unsafe fn apply_profile_camera_override(_base: usize, renderer: usize, slot: i32) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if renderer == 0 || renderer == null {
        return false;
    }
    let idx = slot as usize;
    if idx >= TITLE_PROFILE_SLOT_COUNT {
        return false;
    }
    let read_f32 = |off: usize| -> Option<f32> {
        unsafe { safe_read_i32(renderer + off) }.map(|b| f32::from_bits(b as u32))
    };
    // The push dereferences renderer+0xa8; skip while it is null.
    if unsafe {
        safe_read_usize(renderer + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
    }
    .unwrap_or(0)
        == 0
    {
        return false;
    }
    // Latch the engine baseline once per slot, before the first write. The lock is never held across
    // a game call.
    let baseline = {
        let mut guard = match PROFILE_CAM_BASELINE.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if guard[idx].is_none() {
            let (Some(tx), Some(ty), Some(tz), Some(dist), Some(pitch), Some(yaw), Some(fov)) = (
                read_f32(PROFILE_CAM_TARGET_OFFSET),
                read_f32(PROFILE_CAM_TARGET_OFFSET + 4),
                read_f32(PROFILE_CAM_TARGET_OFFSET + 8),
                read_f32(PROFILE_CAM_DISTANCE_OFFSET),
                read_f32(PROFILE_CAM_PITCH_OFFSET),
                read_f32(PROFILE_CAM_YAW_OFFSET),
                read_f32(PROFILE_CAM_FOV_OFFSET),
            ) else {
                return false;
            };
            // Before the ctor's camera setup runs the fields are 0 / NaN: retry next tick.
            if !(dist.is_finite()
                && dist > 0.001
                && fov.is_finite()
                && fov > 0.0
                && tx.is_finite()
                && ty.is_finite()
                && tz.is_finite()
                && pitch.is_finite()
                && yaw.is_finite())
            {
                return false;
            }
            guard[idx] = Some(ProfileCamBaseline {
                target: [tx, ty, tz],
                distance: dist,
                pitch,
                yaw,
                fov,
            });
            PROFILE_CAM_LATCHED_MASK.fetch_or(1usize << idx, Ordering::SeqCst);
            // Logged per slot, so a slot whose engine baseline differs shows (the
            // `MenuOffscrRendParam` row is 20 for all ten slots).
            append_autoload_debug(format_args!(
                "profile-camera: latched engine baseline slot={idx} target=({tx:.4},{ty:.4},{tz:.4}) distance={dist:.4} pitch_rad={pitch:.4} yaw_rad={yaw:.4} fov_rad={fov:.4}"
            ));
        }
        guard[idx].unwrap()
    };
    // Custom viewport derived from the immutable baseline.
    let target = baseline.target;
    let distance = baseline.distance * PROFILE_CAM_DISTANCE_SCALE;
    let pitch = baseline.pitch + PROFILE_CAM_PITCH_DELTA_RAD;
    // The engine baseline yaw already frames the face; adding the detected model-facing yaw (~-π)
    // orbited to the back of the head. The detection is logged only.
    let _facing_yaw = unsafe { latched_profile_model_facing_yaw(renderer, idx) };
    let yaw = baseline.yaw + PROFILE_CAM_YAW_DELTA_RAD;
    let fov = baseline.fov * PROFILE_CAM_FOV_SCALE;
    // `0x140bbfca0`'s field writes; the validated renderer spans well past +0xa24.
    unsafe {
        core::ptr::write_volatile(
            (renderer + PROFILE_CAM_TARGET_OFFSET) as *mut f32,
            target[0],
        );
        core::ptr::write_volatile(
            (renderer + PROFILE_CAM_TARGET_OFFSET + 4) as *mut f32,
            target[1],
        );
        core::ptr::write_volatile(
            (renderer + PROFILE_CAM_TARGET_OFFSET + 8) as *mut f32,
            target[2],
        );
        core::ptr::write_volatile((renderer + PROFILE_CAM_TARGET_W_OFFSET) as *mut f32, 1.0);
        core::ptr::write_volatile(
            (renderer + PROFILE_CAM_DISTANCE_OFFSET) as *mut f32,
            distance,
        );
        core::ptr::write_volatile((renderer + PROFILE_CAM_PITCH_OFFSET) as *mut f32, pitch);
        core::ptr::write_volatile((renderer + PROFILE_CAM_YAW_OFFSET) as *mut f32, yaw);
        core::ptr::write_volatile((renderer + PROFILE_CAM_FOV_OFFSET) as *mut f32, fov);
    }
    // The engine's builder makes the view matrix (the CSPersCam's). Both functions resolve before
    // it is built, so a refusal cannot leave the renderer half-updated.
    let (Ok(build_addr), Ok(push_addr)) = (
        er_game_base::mem::game_rva_named(
            PROFILE_CAM_BUILD_MATRIX_RVA as u32,
            "PROFILE_CAM_BUILD_MATRIX_RVA",
        ),
        er_game_base::mem::game_rva_named(PROFILE_CAM_PUSH_RVA as u32, "PROFILE_CAM_PUSH_RVA"),
    ) else {
        PROFILE_CAM_LAST_MATRIX_OK.store(0, Ordering::SeqCst);
        return false;
    };
    let build: unsafe extern "system" fn(usize, *mut f32) -> *mut f32 =
        unsafe { core::mem::transmute(build_addr) };
    let mut matrix = [0f32; 16];
    unsafe { build(renderer, matrix.as_mut_ptr()) };
    if !matrix.iter().all(|f| f.is_finite()) {
        PROFILE_CAM_LAST_MATRIX_OK.store(0, Ordering::SeqCst);
        return false;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(
            matrix.as_ptr(),
            (renderer + PROFILE_CAM_VIEW_MATRIX_OFFSET) as *mut f32,
            16,
        );
    }
    let push: unsafe extern "system" fn(usize, usize) = unsafe { core::mem::transmute(push_addr) };
    unsafe { push(renderer, renderer + PROFILE_CAM_PERSCAM_OFFSET) };
    PROFILE_CAM_APPLY_CALLS.fetch_add(1, Ordering::SeqCst);
    PROFILE_CAM_LAST_SLOT.store(idx, Ordering::SeqCst);
    PROFILE_CAM_LAST_MATRIX_OK.store(1, Ordering::SeqCst);
    // The applied orbit, only on success so it pairs with `PROFILE_CAM_LAST_SLOT`; read back with
    // `f32::from_bits(v as u32)`.
    PROFILE_CAM_LAST_TARGET_X_BITS.store(target[0].to_bits() as usize, Ordering::SeqCst);
    PROFILE_CAM_LAST_TARGET_Y_BITS.store(target[1].to_bits() as usize, Ordering::SeqCst);
    PROFILE_CAM_LAST_TARGET_Z_BITS.store(target[2].to_bits() as usize, Ordering::SeqCst);
    PROFILE_CAM_LAST_DISTANCE_BITS.store(distance.to_bits() as usize, Ordering::SeqCst);
    PROFILE_CAM_LAST_PITCH_BITS.store(pitch.to_bits() as usize, Ordering::SeqCst);
    PROFILE_CAM_LAST_YAW_BITS.store(yaw.to_bits() as usize, Ordering::SeqCst);
    PROFILE_CAM_LAST_FOV_BITS.store(fov.to_bits() as usize, Ordering::SeqCst);
    true
}
