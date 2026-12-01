use crate::prelude::*;

/// `base + rva`, or `None` on any build but 2.7.2.0, so another build never calls an arbitrary
/// address on the render path.
#[cfg(windows)]
fn portrait_fn(rva: usize, what: &'static str) -> Option<usize> {
    er_game_base::mem::game_rva_named(rva as u32, what).ok()
}

/// Read a `BoneData` quaternion (4 f32 at `addr`) with fault-guarded reads; `None` on unmapped memory.
///
/// # Safety
///
/// Any address is accepted (every read is `safe_read_*`); a successful read is only a sample.
pub unsafe fn read_quat(addr: usize) -> Option<[f32; 4]> {
    Some([
        f32::from_bits(unsafe { safe_read_i32(addr) }? as u32),
        f32::from_bits(unsafe { safe_read_i32(addr + 4) }? as u32),
        f32::from_bits(unsafe { safe_read_i32(addr + 8) }? as u32),
        f32::from_bits(unsafe { safe_read_i32(addr + 12) }? as u32),
    ])
}

/// Compose the cursor look rotation onto a registered profile holder's Head/Neck/Spine2 local
/// quaternions (post-multiplied onto the current anim pose) and mark all bones model-space dirty, so the
/// `updateBoneModelSpace` original we are about to call rebuilds the final rendered pose with the
/// look-at baked in. Runs on the render thread inside the hook; every read is fault-guarded + bounded.
unsafe fn lookat_write_local(holder: usize) {
    // Realtime mode writes from the draw-phase task; a second post-multiply here would apply the
    // rotation twice.
    if PROFILE_LOOKAT_REALTIME.load(Ordering::SeqCst) {
        return;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let local = unsafe { safe_read_usize(holder + POSEHOLDER_LOCAL_BONE_DATA_OFFSET) }.unwrap_or(0);
    let dirty = unsafe { safe_read_usize(holder + POSEHOLDER_DIRTY_FLAGS_OFFSET) }.unwrap_or(0);
    let skel = unsafe { safe_read_usize(holder + POSEHOLDER_SKELETON_OFFSET) }.unwrap_or(0);
    if !valid(local) || !valid(dirty) || !valid(skel) {
        return;
    }
    let count = unsafe { safe_read_i32(skel + HKA_SKELETON_BONES_SIZE_OFFSET) }.unwrap_or(0);
    if count <= 0 || count as usize > LOOKAT_MAX_BONES {
        return;
    }
    let count = count as usize;
    let yaw = f32::from_bits(PROFILE_LOOKAT_YAW_BITS.load(Ordering::SeqCst) as u32);
    let pitch = f32::from_bits(PROFILE_LOOKAT_PITCH_BITS.load(Ordering::SeqCst) as u32);
    let drives = [
        (
            PROFILE_LOOKAT_HEAD_IDX.load(Ordering::SeqCst),
            LOOKAT_HEAD_YAW_GAIN,
            LOOKAT_HEAD_PITCH_GAIN,
        ),
        (
            PROFILE_LOOKAT_NECK_IDX.load(Ordering::SeqCst),
            LOOKAT_NECK_YAW_GAIN,
            LOOKAT_NECK_PITCH_GAIN,
        ),
        (
            PROFILE_LOOKAT_SPINE2_IDX.load(Ordering::SeqCst),
            LOOKAT_SPINE2_YAW_GAIN,
            LOOKAT_SPINE2_PITCH_GAIN,
        ),
    ];
    let mut any = false;
    for (bidx, yg, pg) in drives {
        if bidx == usize::MAX || bidx >= count {
            continue;
        }
        let q0 = local + bidx * BONE_DATA_STRIDE + BONE_DATA_Q_OFFSET;
        let Some(cur) = (unsafe { read_quat(q0) }) else {
            continue;
        };
        let q = quat_mul(cur, quat_from_yaw_pitch(yaw * yg, pitch * pg));
        if !q.iter().all(|f| f.is_finite()) {
            continue;
        }
        unsafe {
            core::ptr::write_volatile(q0 as *mut f32, q[0]);
            core::ptr::write_volatile((q0 + 4) as *mut f32, q[1]);
            core::ptr::write_volatile((q0 + 8) as *mut f32, q[2]);
            core::ptr::write_volatile((q0 + 12) as *mut f32, q[3]);
        }
        any = true;
    }
    if any {
        for i in 0..count {
            let f = dirty + i * 4;
            let cur = unsafe { safe_read_i32(f) }.unwrap_or(0) as u32;
            unsafe {
                core::ptr::write_volatile(f as *mut u32, cur | POSE_DIRTY_MODEL_SPACE_BIT);
            }
        }
        unsafe {
            core::ptr::write_volatile((holder + POSEHOLDER_IS_UPDATED_OFFSET) as *mut u8, 0);
        }
        PROFILE_LOOKAT_HOOK_HITS.fetch_add(1, Ordering::SeqCst);
    }
}

/// Hook on `updateBoneModelSpace`: for a registered profile holder, write the look-at into the local
/// pose before the original recomputes model-space, so the rotation cascades into the rendered pose.
///
/// # Safety
///
/// MinHook detour over `updateBoneModelSpace`; only the patched call site may enter it.
/// `PROFILE_LOOKAT_HOOK_ORIG` must hold this detour's trampoline. Only holders registered in
/// `PROFILE_LOOKAT_HOLDERS` are written.
pub unsafe extern "system" fn update_bone_model_space_hook(holder: usize) {
    if holder != 0 {
        let ours = PROFILE_LOOKAT_HOLDERS
            .iter()
            .any(|h| h.load(Ordering::SeqCst) == holder);
        if ours {
            unsafe { lookat_write_local(holder) };
        }
    }
    let orig = PROFILE_LOOKAT_HOOK_ORIG.load(Ordering::SeqCst);
    if orig != TITLE_OWNER_SCAN_START_ADDRESS && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize) = unsafe { core::mem::transmute(orig) };
        unsafe { f(holder) };
    }
}

pub fn install_lookat_hook() {
    if PROFILE_LOOKAT_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "lookat-hook: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(target) = game_rva_for_hook(UPDATE_BONE_MODEL_SPACE_RVA as u32) else {
        return;
    };
    match unsafe {
        MhHook::new(
            target as *mut c_void,
            update_bone_model_space_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            PROFILE_LOOKAT_HOOK_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if unsafe { hook.queue_enable() }.is_err() {
                append_autoload_debug(format_args!(
                    "lookat-hook: queue_enable failed for 0x{target:x}"
                ));
                return;
            }
            // Dropping the handle does not uninstall: `MhHook` has no `Drop`.
        }
        Err(status) => {
            append_autoload_debug(format_args!("lookat-hook: MhHook::new failed: {status:?}"));
            return;
        }
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => append_autoload_debug(format_args!(
            "lookat-hook: installed on updateBoneModelSpace 0x{target:x}"
        )),
        status => append_autoload_debug(format_args!(
            "lookat-hook: MH_ApplyQueued failed: {status:?}"
        )),
    }
}

/// Resolve the clean `updateBoneModelSpace` entry to recompute model-space from local bones without
/// re-entering the look-at detour: prefer the hook trampoline (the saved original), else the raw RVA.
/// Pure SIMD math, touches no GX context, so it is safe to call from any phase.
unsafe fn lookat_recompute_fn() -> Option<unsafe extern "system" fn(usize)> {
    let orig = PROFILE_LOOKAT_HOOK_ORIG.load(Ordering::SeqCst);
    if orig != TITLE_OWNER_SCAN_START_ADDRESS && orig != HOOK_ORIGINAL_UNSET {
        return Some(unsafe {
            core::mem::transmute::<usize, unsafe extern "system" fn(usize)>(orig)
        });
    }
    match game_rva(UPDATE_BONE_MODEL_SPACE_RVA as u32) {
        Ok(addr) => {
            Some(unsafe { core::mem::transmute::<usize, unsafe extern "system" fn(usize)>(addr) })
        }
        Err(_) => None,
    }
}

/// Per-frame look-at for one registered profile holder, driven from the draw-phase task: latch the clean
/// idle local quats once (drift-free base), write `base ⊗ delta(yaw,pitch)` into Head/Neck/Spine2 local
/// quats, mark all bones model-space-dirty + `isUpdated=false`, then recompute model-space so the draw
/// that follows skins from the rotated pose. Returns true if any bone was driven. Every read is bounded.
///
/// # Safety
///
/// Writes bone quaternions and dirty flags into the live `PoseHolder`, then calls
/// `updateBoneModelSpace`. The caller guarantees:
///
/// * `holder` is a live Havok `PoseHolder` whose model is built;
/// * the call is on the render thread in the draw phase, between the engine's pose update and
///   the draw that skins from it;
/// * `slot_idx` indexes `PROFILE_LOOKAT_SLOTS` (out of range panics).
pub unsafe fn lookat_apply_realtime(holder: usize, slot_idx: usize, yaw: f32, pitch: f32) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let local = unsafe { safe_read_usize(holder + POSEHOLDER_LOCAL_BONE_DATA_OFFSET) }.unwrap_or(0);
    let dirty = unsafe { safe_read_usize(holder + POSEHOLDER_DIRTY_FLAGS_OFFSET) }.unwrap_or(0);
    let skel = unsafe { safe_read_usize(holder + POSEHOLDER_SKELETON_OFFSET) }.unwrap_or(0);
    if !valid(local) || !valid(dirty) || !valid(skel) {
        return false;
    }
    let count = unsafe { safe_read_i32(skel + HKA_SKELETON_BONES_SIZE_OFFSET) }.unwrap_or(0);
    if count <= 0 || count as usize > LOOKAT_MAX_BONES {
        return false;
    }
    let count = count as usize;
    // Copy out, releasing the lock before any game read.
    let (head, neck, spine2, mut base, latched) = {
        let guard = match PROFILE_LOOKAT_SLOTS.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        match guard[slot_idx] {
            Some(s) => (
                s.head,
                s.neck,
                s.spine2,
                [s.head_base, s.neck_base, s.spine2_base],
                s.base_latched,
            ),
            None => return false,
        }
    };
    // (bone index, yaw gain, pitch gain, base-slot)
    let drives = [
        (head, LOOKAT_HEAD_YAW_GAIN, LOOKAT_HEAD_PITCH_GAIN, 0usize),
        (neck, LOOKAT_NECK_YAW_GAIN, LOOKAT_NECK_PITCH_GAIN, 1usize),
        (
            spine2,
            LOOKAT_SPINE2_YAW_GAIN,
            LOOKAT_SPINE2_PITCH_GAIN,
            2usize,
        ),
    ];
    let q_addr = |bidx: i32| -> Option<usize> {
        if bidx < 0 || bidx as usize >= count {
            None
        } else {
            Some(local + bidx as usize * BONE_DATA_STRIDE + BONE_DATA_Q_OFFSET)
        }
    };
    // Latch the idle base once per rebuild (the slot resets to None on rebuild), before this
    // frame's write.
    if !latched {
        for (bidx, _, _, bslot) in drives {
            if let Some(addr) = q_addr(bidx)
                && let Some(q) = unsafe { read_quat(addr) }
            {
                base[bslot] = q;
            }
        }
        let mut guard = match PROFILE_LOOKAT_SLOTS.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if let Some(s) = guard[slot_idx].as_mut() {
            s.head_base = base[0];
            s.neck_base = base[1];
            s.spine2_base = base[2];
            s.base_latched = true;
        }
    }
    let mut any = false;
    for (bidx, yg, pg, bslot) in drives {
        let Some(addr) = q_addr(bidx) else { continue };
        let q = quat_mul(base[bslot], quat_from_yaw_pitch(yaw * yg, pitch * pg));
        if !q.iter().all(|f| f.is_finite()) {
            continue;
        }
        unsafe {
            core::ptr::write_volatile(addr as *mut f32, q[0]);
            core::ptr::write_volatile((addr + 4) as *mut f32, q[1]);
            core::ptr::write_volatile((addr + 8) as *mut f32, q[2]);
            core::ptr::write_volatile((addr + 12) as *mut f32, q[3]);
        }
        any = true;
    }
    if !any {
        return false;
    }
    for i in 0..count {
        let f = dirty + i * 4;
        let cur = unsafe { safe_read_i32(f) }.unwrap_or(0) as u32;
        unsafe {
            core::ptr::write_volatile(f as *mut u32, cur | POSE_DIRTY_MODEL_SPACE_BIT);
        }
    }
    unsafe {
        core::ptr::write_volatile((holder + POSEHOLDER_IS_UPDATED_OFFSET) as *mut u8, 0);
    }
    if let Some(recompute) = unsafe { lookat_recompute_fn() } {
        unsafe { recompute(holder) };
    }
    PROFILE_LOOKAT_HOOK_HITS.fetch_add(1, Ordering::SeqCst);
    true
}

/// Frames the four inner GX resources must stay non-null and unchanged before we drive.
///
/// The native offscreen path (`0x141a88900` -> `0x141a06340`) checks only the wrapper pointers at
/// `off+0x40..0x58`, then loads each wrapper's resource from `wrapper+0x40` unchecked. A
/// `wrapper+0x40 == 0` faulted the GX state classifier at rcx=0x20 (Windows crash 2026-07-14).
/// The async build worker seeds `wrapper` first and `wrapper+0x40` later, on another thread and on
/// every rebuild, so only pointers stable across consecutive frames show it is not mid-rebuild.
const PROFILE_OFFSCREEN_SETTLE_FRAMES: usize = 8;
static PROFILE_OFFSCREEN_SETTLE_INNERS: [AtomicUsize; 4] = [
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
];
pub use er_telemetry_core::counters::PROFILE_OFFSCREEN_SETTLE_COUNT;

unsafe fn profile_offscreen_gx_resources_ready(off: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if off == 0 || off == null {
        PROFILE_OFFSCREEN_SETTLE_COUNT.store(0, Ordering::SeqCst);
        return false;
    }
    let mut inners = [0usize; 4];
    for (i, field) in [0x40usize, 0x48, 0x50, 0x58].into_iter().enumerate() {
        let wrapper = unsafe { safe_read_usize(off + field) }.unwrap_or(0);
        if wrapper == 0 || wrapper == null {
            PROFILE_OFFSCREEN_SETTLE_COUNT.store(0, Ordering::SeqCst);
            return false;
        }
        let resource = unsafe { safe_read_usize(wrapper + 0x40) }.unwrap_or(0);
        if resource == 0 || resource == null {
            PROFILE_OFFSCREEN_SETTLE_COUNT.store(0, Ordering::SeqCst);
            return false;
        }
        inners[i] = resource;
    }
    let mut changed = false;
    for (i, &inner) in inners.iter().enumerate() {
        if PROFILE_OFFSCREEN_SETTLE_INNERS[i].swap(inner, Ordering::SeqCst) != inner {
            changed = true;
        }
    }
    if changed {
        PROFILE_OFFSCREEN_SETTLE_COUNT.store(0, Ordering::SeqCst);
        return false;
    }
    PROFILE_OFFSCREEN_SETTLE_COUNT.fetch_add(1, Ordering::SeqCst) + 1
        >= PROFILE_OFFSCREEN_SETTLE_FRAMES
}

/// Loading portrait draw tick, a recurring `CSTaskGroupIndex::GameSceneDraw` task: it runs on the
/// render thread inside a recording GX frame (in FrameBegin the GX subcontext pool is empty and
/// the draw is a black no-op). Each frame it keeps the portrait renderer alive, runs the
/// draw/publish pump, and publishes a neutral pose.
///
/// # Safety
///
/// `base` must be the running `eldenring.exe` image base: RVAs added to it are called and
/// written. `task_data` must be the live `FD4TaskData` of a `GameSceneDraw` task, on its render
/// thread; from any other thread the draw races the engine's own recording.
pub unsafe fn profile_lookat_realtime_draw_tick(base: usize, task_data: &FD4TaskData) {
    if !portrait_overlay_enabled() {
        return;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if base == 0 || base == null {
        return;
    }
    // The portrait stops when the cover stops (`BOOT_VIEW_STOPPED`), the semaphore the bar, the
    // background and `portrait_loadwin_try_release_window_state` share. The world clock goes live
    // while the plate is still filling, so stopping on it froze the head mid-screen; on the
    // ProfileSelect path `fresh_deser` stays 0 all session.
    //
    // Backstop, so the pipeline never runs in gameplay: if the cover never armed (no draws, so it
    // never stops), stop once a switch epoch's (`cur != 0`) world goes live. Epoch 0 is exempt:
    // the world clock goes live mid boot screen (run product-continue-direct-20260729-205115
    // published nothing for the whole ~12.7s cover), and `portrait_pipeline_idle_in_gameplay`
    // covers it. Stopping clears PROFILE_LOOKAT_REALTIME, so `per_frame_push_hook` passes through.
    {
        if er_telemetry_core::counters::BOOT_VIEW_STOPPED.load(Ordering::SeqCst) != 0 {
            PROFILE_LOOKAT_REALTIME.store(false, Ordering::SeqCst);
            return;
        }
        let cover_never_armed =
            er_telemetry_core::counters::BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst) == 0;
        let cur = er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT
            .load(Ordering::SeqCst);
        if cover_never_armed
            && cur != 0
            && er_telemetry_core::counters::BOOT_VIEW_EPOCH_WORLD_LIVE.load(Ordering::SeqCst) == cur
        {
            PROFILE_LOOKAT_REALTIME.store(false, Ordering::SeqCst);
            return;
        }
    }
    er_telemetry_core::counters::PORTRAIT_LAST_DRAW_TICK_MS.store(
        crate::host::boot_view_epoch_ms().max(1) as usize,
        Ordering::SeqCst,
    );
    // The 0x16568b0 detour passes through; the per-frame push hook owns the pose write.
    PROFILE_LOOKAT_REALTIME.store(true, Ordering::SeqCst);
    install_per_frame_push_hook();
    let _frame = PROFILE_LOOKAT_DRAW_FRAME.fetch_add(1, Ordering::SeqCst);
    let (yaw, pitch) = (0.0f32, 0.0f32);
    PROFILE_LOOKAT_YAW_BITS.store(yaw.to_bits() as usize, Ordering::SeqCst);
    PROFILE_LOOKAT_PITCH_BITS.store(pitch.to_bits() as usize, Ordering::SeqCst);
    // draw_step (0x1409ab8e0 -> per-slot 0x140bb8e90) is a ClearRTV (0x141e8e4c0), not a
    // rasterize. After Continue the offscreen is one texture (RT == SRV), so clearing it every
    // frame wipes the head before GFx samples it: skip it once our own table is built.
    if PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst) == 0
        && let Some(address) = portrait_fn(PROFILE_DRAW_STEP_RVA, "PROFILE_DRAW_STEP_RVA")
    {
        let draw_step: unsafe extern "system" fn() = unsafe { core::mem::transmute(address) };
        unsafe { draw_step() };
        PROFILE_LOOKAT_RENDER_DRIVES.fetch_add(1, Ordering::SeqCst);
    }
    // Until our loading-screen table is built, the ProfileSelect renderer (a static 256x256) must
    // not become the published source.
    if PROFILE_LOADSCREEN_TABLE_OWNED.load(Ordering::SeqCst) == 0 {
        return;
    }
    // The engine's RT->SRV resolve almost never fires after Continue, so copy the target slot's RT
    // (renderer+0xa8) into its SRV (offscreen+0x10's CSGxTexture) ourselves, every frame.
    {
        // The target slot, not `portrait_loaded_slot()` (ac0): ac0 names the old character until
        // the switch deserialize flips it, and binding it published a frozen prior-character head.
        // table[target] may be null early (the spare nulled it); the tick then idles.
        let slot = portrait_target_slot();
        // Incarnation (slot + 1; 0 = unset): apply_depth_alpha_key trips PROFILE_MASK_STALE_REUSE
        // when a mask from another incarnation is reused.
        crate::PROFILE_PORTRAIT_INCARNATION.store(
            if slot >= 0 { slot as usize + 1 } else { 0 },
            Ordering::SeqCst,
        );
        let r = unsafe { safe_read_usize(portrait_renderer_table_entry(base, slot)) }.unwrap_or(0);
        // Count which gate blocked the pump.
        if r == 0 || r == null {
            PORTRAIT_PUMP_BLOCK_R.fetch_add(1, Ordering::SeqCst);
        } else if unsafe { safe_read_usize(r) }.unwrap_or(0)
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
            )
        {
            PORTRAIT_PUMP_BLOCK_VTABLE.fetch_add(1, Ordering::SeqCst);
        }
        if r != 0
            && r != null
            && unsafe { safe_read_usize(r) }.unwrap_or(0)
                == er_game_base::mem::game_data_addr(
                    base,
                    TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
                    "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
                )
        {
            let off = unsafe {
                safe_read_usize(r + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
            }
            .unwrap_or(0);
            if off == 0 || off == null {
                PORTRAIT_PUMP_BLOCK_OFF.fetch_add(1, Ordering::SeqCst);
            }
            // Drive only while ours is the single live profile model. With the Load Profile menu's
            // models live, the drive dereferenced a freed render object in the GX accessor chain
            // (1.16.1 dump: FUN_141214c80 -> FUN_141140ce0, read of 0x7ffe00000011) and read back
            // the wrong character.
            let live_models = unsafe { count_live_profile_models(base) };
            let stable_target_only = off != 0 && off != null && live_models == 1;
            if off != 0 && off != null && !stable_target_only {
                PROFILE_MULTI_MODEL_PUBLISH_SKIPS.fetch_add(1, Ordering::SeqCst);
            }
            if off != 0 && off != null && live_models > 1 {
                PORTRAIT_PUMP_BLOCK_MULTI.fetch_add(1, Ordering::SeqCst);
            }
            let off_resources_ready =
                off != 0 && off != null && unsafe { profile_offscreen_gx_resources_ready(off) };
            if off != 0 && off != null && !off_resources_ready {
                let n = PORTRAIT_PUMP_BLOCK_OFF_RESOURCE.fetch_add(1, Ordering::SeqCst) + 1;
                if n <= 4 || n.is_power_of_two() {
                    append_autoload_debug(format_args!(
                        "profile-drive-resource-skip #{n}: offscreen=0x{off:x} has a null native GX resource wrapper(+0x40/+0x48/+0x50/+0x58 or wrapper+0x40); skipping extra profile draw to avoid the 0x141e937f0 rcx=0x20 AV"
                    ));
                }
            }
            // The update task (state machine + anim step + transforms) is under-scheduled after
            // Continue, and the kick's +0x755 rebuild only advances on its ticks, so pump it even
            // with the model dead: gating on a live model deadlocked the rebuild. The task bodies
            // self-guard on model/X.
            //
            // A game-thread renderer teardown can race this drive; the teardown fence closes it:
            // the pump raises PROFILE_IN_OUR_DRIVE, then drives only while
            // PROFILE_RENDERER_TEARDOWN_FENCE is down, while the teardown raises the fence and
            // waits for the busy flag (both SeqCst; see profile_renderer_teardown_spare_hook).
            if portrait_render_drive_enabled()
                && off != 0
                && off != null
                && off_resources_ready
                && live_models <= 1
            {
                // Log the null->valid model transition, to time the async build.
                {
                    pub use er_telemetry_core::counters::MODEL_WAS_LIVE;
                    let m = unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                        .unwrap_or(0);
                    let live_now = (m != 0 && m != null) as usize;
                    let was = MODEL_WAS_LIVE.swap(live_now, Ordering::SeqCst);
                    if live_now == 1 && was == 0 {
                        append_autoload_debug(format_args!(
                            "portrait-model-LIVE: model_ins=0x{m:x} on r=0x{r:x} (stamp this line's +ms against the build kick's for the async build duration)"
                        ));
                    }
                }
                let captured = PROFILE_DRAW_TASK_CTX.load(Ordering::SeqCst);
                let own = task_data as *const FD4TaskData as usize;
                // A captured ctx whose +8 delta-time is 0 freezes the anim; use our own task_data
                // when the captured dt is not a sane frame delta.
                let td = if captured != 0 && captured != null {
                    let cap_dt = f32::from_bits(
                        (unsafe { safe_read_usize(captured + 8) }.unwrap_or(0) & 0xffff_ffff)
                            as u32,
                    );
                    if cap_dt > 0.0 && cap_dt < 1.0 {
                        captured
                    } else {
                        own
                    }
                } else {
                    own
                };
                // The menu idle loops natively on a 3.0s cycle (anim entry +0x54), so no restart
                // is needed.
                PROFILE_IN_OUR_DRIVE.store(true, Ordering::SeqCst);
                // Fence check after the busy-flag store (Dekker order).
                let cs_cloth = unsafe {
                    safe_read_usize(er_game_base::mem::game_data_addr(
                        base,
                        CS_CLOTH_GLOBAL_RVA,
                        "CS_CLOTH_GLOBAL_RVA",
                    ))
                }
                .unwrap_or(0);
                if PROFILE_RENDERER_TEARDOWN_FENCE.load(Ordering::SeqCst) != 0 {
                    PROFILE_IN_OUR_DRIVE.store(false, Ordering::SeqCst);
                    PROFILE_DRIVE_FENCE_SKIPS.fetch_add(1, Ordering::SeqCst);
                } else if cs_cloth == 0 || cs_cloth == null {
                    // CSCloth is torn down (shutdown or return to title) before our task stops. The
                    // model's cloth release (0x1409f18c0) then DLPanics "accessed an uninitialized
                    // singleton", a native abort catch_unwind cannot stop. CSCloth is live in every
                    // other era, so this skips no real render.
                    PROFILE_IN_OUR_DRIVE.store(false, Ordering::SeqCst);
                    let skips = PROFILE_DRIVE_CLOTH_SKIPS.fetch_add(1, Ordering::SeqCst) + 1;
                    if skips <= 4 {
                        append_autoload_debug(format_args!(
                            "profile-drive-cloth-skip #{skips}: CSCloth singleton (base+0x{CS_CLOTH_GLOBAL_RVA:x}) is null -- world cloth manager torn down; SKIPPING profile model update/draw so the cloth release can't DLPanic (prevents the exit-time CTD). r=0x{r:x}"
                        ));
                    }
                } else {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        // Scene-alpha clear disabled: the backdrop is redrawn each frame, so the
                        // clear alone keys nothing (run 7eefdbd).
                        let _ = crate::portrait_alpha0_clear;
                        if let Some(address) = portrait_fn(
                            PROFILE_MODEL_UPDATE_TASK_RVA,
                            "PROFILE_MODEL_UPDATE_TASK_RVA",
                        ) {
                            let update: unsafe extern "system" fn(usize, usize) =
                                unsafe { core::mem::transmute(address) };
                            unsafe { update(r, td) };
                        }
                        // The draw task is what per_frame_push_hook detours; the hook runs the
                        // original through its trampoline.
                        unsafe { per_frame_push_hook(r, td) };
                    }));
                    PROFILE_IN_OUR_DRIVE.store(false, Ordering::SeqCst);
                    PROFILE_PERFRAME_MODEL_DRAWS.fetch_add(1, Ordering::SeqCst);
                    // Should track display frames ~1:1; far fewer means the head froze.
                    PROFILE_DRIVE_FRAMES_WINDOW.fetch_add(1, Ordering::SeqCst);
                }
            }
            if stable_target_only {
                // RE: the portrait tonemap filter is *(*(*(off+0x48)+0x38)+0xbf50), gamma at +0x60,
                // exposure at +0x8c. Left at the game's values.
                let trc = unsafe {
                    safe_read_usize(off + TITLE_CUSTOM_COVER_PROFILE_OFFSCREEN_TEX_RESCAP_OFFSET)
                }
                .unwrap_or(0);
                let srv_gx = if trc != 0 && trc != null {
                    unsafe {
                        safe_read_usize(trc + TITLE_CUSTOM_COVER_TEX_RESCAP_GX_TEXTURE_OFFSET)
                    }
                    .unwrap_or(0)
                } else {
                    0
                };
                // Not called: 0x140bba880 -> 0x140bb8e90 only ClearRTVs the offscreen RT (decompile),
                // and every frame it erased the engine's own head renders. The counter stays.
                let _ = PROFILE_OFFSCREEN_DRIVE_RVA;
                if portrait_render_drive_enabled() {
                    PROFILE_RENDER_DRIVE_HITS.fetch_add(1, Ordering::SeqCst);
                }
                // The engine's profile update and draw CSEzUpdateTasks (0x140bbc310 / 0x140bbc2c0)
                // run only ~4-19 times per loading screen after Continue, so the drive above calls
                // them each frame with our FD4TaskData (only its +8 delta-time is read). Guarded on
                // model_ins (+0x778) and X (+0x948), i.e. STEP_Wait_Play reached.
                if portrait_render_drive_enabled() {
                    let model_ins =
                        unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                            .unwrap_or(0);
                    let loc = unsafe { safe_read_usize(r + 0x948) }.unwrap_or(0);
                    if model_ins != 0 && model_ins != null && loc != 0 && loc != null {
                        // One-shot: log the model's node array (+0x28..+0x100, 27 slots), each of
                        // which the model submit (0x1409eb100) draws; one is the backdrop box.
                        if PROFILE_MODEL_PARTS_DUMPED.swap(1, Ordering::SeqCst) == 0 {
                            let mut parts = String::new();
                            for s in 0..27usize {
                                let p = unsafe { safe_read_usize(model_ins + 0x28 + s * 8) }
                                    .unwrap_or(0);
                                if p != 0 && p != null {
                                    let vt = unsafe { safe_read_usize(p) }.unwrap_or(0);
                                    parts.push_str(&format!(
                                        " [{s}]=0x{p:x}(vt_rva=0x{:x})",
                                        vt.wrapping_sub(base)
                                    ));
                                }
                            }
                            append_autoload_debug(format_args!(
                                "model-parts: model_ins=0x{model_ins:x} nodes(+0x28..+0x100):{parts}"
                            ));
                        }
                        // Rebuild tripwire: sample the step-machine latches and re-run
                        // STEP_Wait_Play's FaceData compare. A ~100% mismatch rate means the step
                        // invalidates the model every tick; nonzero latch bytes mean a latch raiser.
                        PORTRAIT_DRIVE_TICKS.fetch_add(1, Ordering::SeqCst);
                        let l754 = unsafe { safe_read_u8(r + 0x754) }.unwrap_or(0xff);
                        let l755 = unsafe { safe_read_u8(r + 0x755) }.unwrap_or(0xff);
                        let l756 = unsafe { safe_read_u8(r + 0x756) }.unwrap_or(0xff);
                        let fd_neq = {
                            let get_buf_addr = portrait_fn(
                                PROFILE_FACEDATA_BUFFER_RVA,
                                "PROFILE_FACEDATA_BUFFER_RVA",
                            )
                            .unwrap_or(0);
                            // Without a verified address, answer "not different".
                            let buf = if get_buf_addr == 0 {
                                0
                            } else {
                                let get_buf: unsafe extern "system" fn(usize, u8) -> usize =
                                    unsafe { core::mem::transmute(get_buf_addr) };
                                unsafe { get_buf(r + PROFILE_RENDERER_FACEDATA_OBJ_OFFSET, 1) }
                            };
                            if buf != 0 && buf != null {
                                let a = unsafe {
                                    std::slice::from_raw_parts(
                                        buf as *const u8,
                                        PROFILE_FACEDATA_CMP_LEN,
                                    )
                                };
                                let b = unsafe {
                                    std::slice::from_raw_parts(
                                        (r + PROFILE_RENDERER_FACEDATA_CMP_OFFSET) as *const u8,
                                        PROFILE_FACEDATA_CMP_LEN,
                                    )
                                };
                                a != b
                            } else {
                                false
                            }
                        };
                        if fd_neq {
                            PORTRAIT_FACEDATA_NEQ_TICKS.fetch_add(1, Ordering::SeqCst);
                        }
                        // Idle anim bind. The native pipeline binds anim id 0, the static menu
                        // pose; bind a real idle so the anim step moves it. Same call shape as the
                        // engine's binds (force=1, mode=0); success is the +0x96c handle leaving
                        // the null sentinel, the update task's own gate. Keyed to the (renderer,
                        // anim-holder) pair, because the loading window rebuilds the model.
                        if PORTRAIT_ANIM_BOUND_RENDERER.load(Ordering::SeqCst) != r
                            || PORTRAIT_ANIM_BOUND_LOC.load(Ordering::SeqCst) != loc
                        {
                            let sentinel = unsafe {
                                safe_read_usize(er_game_base::mem::game_data_addr(
                                    base,
                                    PROFILE_ANIM_NULL_HANDLE_RVA,
                                    "PROFILE_ANIM_NULL_HANDLE_RVA",
                                ))
                            }
                            .unwrap_or(0)
                                & 0xffff_ffff;
                            PORTRAIT_ANIM_SENTINEL.store(sentinel, Ordering::SeqCst);
                            let handle_at = |r: usize| {
                                unsafe { safe_read_usize(r + PROFILE_ANIM_HANDLE_OFFSET) }
                                    .unwrap_or(0)
                                    & 0xffff_ffff
                            };
                            let before = handle_at(r);
                            PORTRAIT_ANIM_HANDLE_BEFORE.store(before, Ordering::SeqCst);
                            let id968_pre =
                                unsafe { safe_read_usize(r + 0x968) }.unwrap_or(0) & 0xffff_ffff;
                            // The idle follows the save record's arm style, not the renderer's stage
                            // (`renderer+0x130`), which read 1 for a record saying 3
                            // (`RightBothHands`), measured 2026-09-07. The model build never reads
                            // armStyle.
                            let arm_style = portrait_equip_unpack(
                                PORTRAIT_EQUIP_RECORD_ARM_STYLE.load(Ordering::SeqCst),
                            );
                            // The model instance places the weapons: `CSChrAsmModelIns` owns
                            // `chrAsmArmStyle` (+0x328). Without it the off-hand is held out to the
                            // side. Same source as the idle, so pose and placement agree.
                            if let Some(model_ins) =
                                unsafe { safe_read_usize(r + PROFILE_RENDERER_MODEL_INS_OFFSET) }
                                    .filter(|m| {
                                        *m != 0
                                            && unsafe { er_game_base::mem::is_heap_aligned_ptr(*m) }
                                    })
                            {
                                let at = model_ins + CHR_ASM_MODEL_INS_ARM_STYLE_OFFSET;
                                // Read first to prove the dword is mapped.
                                if unsafe { safe_read_i32(at) }.is_some() {
                                    // SAFETY: `model_ins` is the renderer's own live `CSChrAsmModelIns` (880 bytes),
                                    // heap-aligned and just proven readable at this offset, on the game thread.
                                    unsafe { core::ptr::write_volatile(at as *mut i32, arm_style) };
                                    PORTRAIT_MODEL_ARM_STYLE_WRITES.fetch_add(1, Ordering::SeqCst);
                                    if let Some(back) = unsafe { safe_read_i32(at) } {
                                        PORTRAIT_MODEL_ARM_STYLE_READBACK
                                            .store(portrait_equip_pack(back), Ordering::SeqCst);
                                    }
                                }
                            }
                            let mut outcome = 2usize;
                            let mut bound_id = -1i32;
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let bind_addr =
                                    portrait_fn(PROFILE_ANIM_BIND_RVA, "PROFILE_ANIM_BIND_RVA")
                                        .unwrap_or(0);
                                if bind_addr == 0 {
                                    return;
                                }
                                let bind: unsafe extern "system" fn(usize, *const i32, u8, u8) =
                                    unsafe { core::mem::transmute(bind_addr) };
                                for &id in portrait_idle_anim_ids(arm_style).iter() {
                                    PORTRAIT_ANIM_BIND_ATTEMPTS.fetch_add(1, Ordering::SeqCst);
                                    unsafe { bind(r, &id, 1, 0) };
                                    let h = handle_at(r);
                                    PORTRAIT_ANIM_HANDLE.store(h, Ordering::SeqCst);
                                    if h != sentinel && h != 0xffff_ffff {
                                        bound_id = id;
                                        outcome = 1;
                                        break;
                                    }
                                }
                            }));
                            if outcome == 1 {
                                PORTRAIT_ANIM_BOUND_ID.store(bound_id as usize, Ordering::SeqCst);
                            }
                            PORTRAIT_ANIM_BIND_STATE.store(outcome, Ordering::SeqCst);
                            PORTRAIT_ANIM_BOUND_RENDERER.store(r, Ordering::SeqCst);
                            PORTRAIT_ANIM_BOUND_LOC.store(loc, Ordering::SeqCst);
                            append_autoload_debug(format_args!(
                                "portrait-anim-bind: r=0x{r:x} loc=0x{loc:x} latches={l754:x}/{l755:x}/{l756:x} fd_neq={fd_neq} id968_pre={id968_pre} sentinel=0x{sentinel:x} handle before=0x{before:x} after=0x{:x} -> {}",
                                PORTRAIT_ANIM_HANDLE.load(Ordering::SeqCst),
                                if outcome == 1 {
                                    format!("BOUND idle anim {bound_id} (arm_style={arm_style})")
                                } else {
                                    "no candidate resolved (static pose kept)".to_owned()
                                },
                            ));
                        }
                    }
                }
                // The copy takes the SRV from srv_gx and the largest other texture in the offscreen
                // nest as the content RT.
                if srv_gx != 0 && srv_gx != null {
                    if unsafe { copy_offscreen_rt_to_srv(off, srv_gx) } {
                        PROFILE_RT_SRV_COPIES.fetch_add(1, Ordering::SeqCst);
                        PROFILE_RT_SRV_COPIES_WINDOW.fetch_add(1, Ordering::SeqCst);
                    }
                    // One-shot dump (slot 102) of the largest non-SRV texture in the nest.
                    if PROFILE_CONTENT_EXCL_DUMPED.swap(1, Ordering::SeqCst) == 0 {
                        if let Some((cw, ch, cpx)) =
                            unsafe { readback_excluding_rgba8(off, srv_gx) }
                        {
                            dump_portrait_rgba(102, cw, ch, &cpx);
                        } else {
                            PROFILE_CONTENT_EXCL_DUMPED.store(0, Ordering::SeqCst);
                        }
                    }
                    // Publish every frame. The content RT is resolved fresh each frame: the 1024 resize
                    // recreates it, so a cached handle dangled and read black ~98%. Inside the
                    // validated block a resolve cannot race a teardown free.
                    if portrait_render_drive_enabled() {
                        // The render thread resolves color and depth on one fence, copies both into a
                        // ring slot and waits, so the game RT is released here. The worker de-swizzles,
                        // masks and publishes from our staging buffers, never a game pointer. A busy
                        // slot or failed resolve skips this frame.
                        if let Some(staged) =
                            unsafe { crate::readback_offscreen_color_depth_staged(off) }
                        {
                            let incarnation =
                                crate::PROFILE_PORTRAIT_INCARNATION.load(Ordering::SeqCst);
                            let pipeline_gen = PORTRAIT_PIPELINE_GEN.load(Ordering::SeqCst);
                            // Motion-log scalars, snapshotted here: the worker cannot read game memory.
                            let (anim_t, dt_cap, scene_reg) = {
                                let r_now = unsafe {
                                    safe_read_usize(portrait_renderer_table_entry(
                                        base,
                                        portrait_loaded_slot(),
                                    ))
                                }
                                .unwrap_or(0);
                                if r_now != 0 && r_now != null {
                                    let x = unsafe { safe_read_usize(r_now + 0x948) }.unwrap_or(0);
                                    let h = unsafe {
                                        safe_read_usize(r_now + PROFILE_ANIM_HANDLE_OFFSET)
                                    }
                                    .unwrap_or(0)
                                        & 0xffff;
                                    let anim_t = if x != 0 && x != null {
                                        let entries =
                                            unsafe { safe_read_usize(x + 8) }.unwrap_or(0);
                                        if entries != 0 && entries != null {
                                            f32::from_bits(
                                                (unsafe {
                                                    safe_read_usize(entries + h * 0x68 + 0x54)
                                                }
                                                .unwrap_or(0)
                                                    & 0xffff_ffff)
                                                    as u32,
                                            )
                                        } else {
                                            -1.0
                                        }
                                    } else {
                                        -1.0
                                    };
                                    let td = PROFILE_DRAW_TASK_CTX.load(Ordering::SeqCst);
                                    let dt = if td != 0 && td != null {
                                        f32::from_bits(
                                            (unsafe { safe_read_usize(td + 8) }.unwrap_or(0)
                                                & 0xffff_ffff)
                                                as u32,
                                        )
                                    } else {
                                        -1.0
                                    };
                                    let off_now = unsafe {
                                        safe_read_usize(
                                            r_now
                                                + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET,
                                        )
                                    }
                                    .unwrap_or(0);
                                    let scene_reg = if off_now != 0 && off_now != null {
                                        unsafe { safe_read_u8(off_now + 0x58) }.unwrap_or(0xff)
                                    } else {
                                        0xff
                                    };
                                    (anim_t, dt, scene_reg)
                                } else {
                                    (-1.0f32, -1.0f32, 0xffu8)
                                }
                            };
                            let dt_own = f32::from_bits(
                                (unsafe {
                                    safe_read_usize(task_data as *const FD4TaskData as usize + 8)
                                }
                                .unwrap_or(0)
                                    & 0xffff_ffff) as u32,
                            );
                            let job = crate::PortraitFrameJob {
                                slot: staged.slot,
                                cw: staged.cw,
                                ch: staged.ch,
                                cformat: staged.cformat,
                                c_rowpitch: staged.c_rowpitch,
                                c_total: staged.c_total,
                                dw: staged.dw,
                                dh: staged.dh,
                                d_rowpitch: staged.d_rowpitch,
                                d_total: staged.d_total,
                                rt_cand: staged.color_cand,
                                color_from_bundle: staged.color_from_bundle,
                                incarnation,
                                pipeline_gen,
                                anim_t,
                                dt_cap,
                                dt_own,
                                scene_reg,
                            };
                            crate::portrait_worker_submit(job);
                        }
                    }
                }
            }
        }
    }
    // Mid-window fast-fail: driven frames, no successful RT->SRV copy, nothing published.
    //
    // Unreachable on this build (run br-20260831-160354-2513): `PROFILE_DRIVE_FRAMES_WINDOW` sits
    // behind `off_resources_ready`, shut all run (`oracle_portrait_pump_block_off_resource = 710`),
    // and `PROFILE_RT_SRV_COPIES_WINDOW` read 0 even in windows that published 181 and 268 clean
    // portraits, so publishing does not depend on that copy. Repointing the first arm at
    // `PROFILE_RENDER_DRIVE_HITS` alone would trip every healthy window on tick 1. The window-close
    // check in `loading_portrait_window_reset` is the live one; `copies_total=` on the window-reset
    // line records why `copy_offscreen_rt_to_srv` never succeeds.
    if PORTRAIT_WINDOW_PUBLISH_FAIL_LATCHED.load(Ordering::SeqCst) == 0
        && PROFILE_PUBLISH_CLEAN_WINDOW.load(Ordering::SeqCst) == 0
        && PROFILE_DRIVE_FRAMES_WINDOW.load(Ordering::SeqCst) > PORTRAIT_PUBLISH_FAIL_GRACE_DRIVES
        && PROFILE_RT_SRV_COPIES_WINDOW.load(Ordering::SeqCst) == 0
    {
        PORTRAIT_WINDOW_PUBLISH_FAIL_LATCHED.store(1, Ordering::SeqCst);
        let cause = PORTRAIT_LAST_SKIP_CLASS.load(Ordering::SeqCst);
        PORTRAIT_WINDOW_PUBLISH_FAIL_CAUSE.store(cause, Ordering::SeqCst);
        let n = PORTRAIT_WINDOW_PUBLISH_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "present-overlay: PORTRAIT PUBLISH FAILURE #{n} (FAST-FAIL) -- drove {} frames, published 0 (cause={}); the render did not land the frame it was driven. HARNESS MUST FAIL until the root render is fixed",
            PROFILE_DRIVE_FRAMES_WINDOW.load(Ordering::SeqCst),
            match cause {
                1 => "torn",
                2 => "unkeyed",
                3 => "badiou",
                4 => "lowmask",
                _ => "unknown",
            }
        ));
    }
    // The spared renderer is not driven: the Continue teardown frees its model's render deps
    // (writing a model into its +0x778 faulted 28ms later), so it rendered a stale previous
    // character. The live render comes only from our own renderer (`force_profile_render_tick`).
    let _ = (
        LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst),
        null,
    );
    let _ = PROFILE_OFFSCREEN_DRIVE_RVA;
    // Sample whether a GX render pass is queued, the precondition for any offscreen pixels.
    unsafe { profile_gx_queue_sample(base) };
    // Selftest pixel oracle: nonblack% and hash-change% of the live slot's RT. It self-gates on a
    // live model; LOOKAT_RT_SAMPLE_INTERVAL no longer throttles it.
    let _ = LOOKAT_RT_SAMPLE_INTERVAL;
    if PROFILE_LOOKAT_SELFTEST_ON.load(Ordering::SeqCst) {
        unsafe { profile_lookat_rt_sample(base) };
    }
}
