#[allow(unused_imports)]
use super::*;

// Engine-loop oracles: frame pacing, the GameMan save-manager lanes, and the switch/step/flip/
// present/composite timing semaphores.
//
// [`write_frame_pacing_oracles`] is separate because it must run even when `game_module_base`
// cannot be resolved.

/// Emitted even without a resolved game module -- it reads only our own frame-time counters.
pub(super) fn write_frame_pacing_oracles(body: &mut String) {
    // Current EMA fps and the per-epoch worst-frame fps, written each game-task frame.
    {
        use std::sync::atomic::Ordering;
        let ema_us = crate::constants::FRAME_TIME_EMA_US
            .load(Ordering::Relaxed)
            .max(1);
        let worst_us = crate::constants::FRAME_TIME_WORST_US.load(Ordering::Relaxed);
        let fps = 1_000_000.0f32 / ema_us as f32;
        let min_fps = if worst_us > 0 {
            1_000_000.0f32 / worst_us as f32
        } else {
            fps
        };
        body.push_str(&format!(
            "  \"oracle_fps\": {fps:.1},\n  \"oracle_min_fps\": {min_fps:.1},\n  \"oracle_frame_ms\": {:.2},\n",
            ema_us as f32 / 1000.0
        ));
    }
}

pub(super) fn write_engine_loop_oracles(body: &mut String, base: usize) {
    const GAME_MAN_SAVE_STATE_B80_OFFSET: usize = core::mem::offset_of!(GameMan, save_state);
    const GAME_MAN_SAVED_MAP_C30_OFFSET: usize =
        core::mem::offset_of!(GameMan, stay_in_multiplay_area_saved_rotation)
            + core::mem::size_of::<fromsoftware_shared::F32Vector4>()
            + core::mem::size_of::<fromsoftware_shared::F32Vector4>();
    const READ_FAIL_SENTINEL: i32 = -1;
    const NULL_PTR: usize = 0;
    // GameMan b80 (`GameMan::saveState`, set by the save lane and the load lane; nonzero once
    // continue is confirmed) and c30 (`stayInMultipleAreaBlockId`, the saved map id).
    //
    // The keys `oracle_load_in_progress_b80` / `oracle_saved_map_c30` are a wire format:
    // archived `save-files/**/er-effects-telemetry.json` snapshots match on them.
    // `scripts/er-readiness-watch.py` and `switch-character-oracle.py` compare c30 with the save
    // file's body+0x04, the dword the deserializer (0x14067d070; 1.16.2 `FUN_14067bd70`) writes
    // here.
    let gm = crate::game_man_ptr_or_null();
    let read_i32 = |addr: usize| -> i32 {
        unsafe { crate::safe_read_usize(addr) }.map_or(READ_FAIL_SENTINEL, |v| v as u32 as i32)
    };
    let (b80, c30) = if gm == NULL_PTR {
        (READ_FAIL_SENTINEL, READ_FAIL_SENTINEL)
    } else {
        (
            read_i32(gm + GAME_MAN_SAVE_STATE_B80_OFFSET),
            read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET),
        )
    };
    body.push_str(&format!(
        "  \"oracle_load_in_progress_b80\": {b80},\n  \"oracle_saved_map_c30\": \"{c30:#x}\",\n"
    ));
    write_title_load_route_oracles(body);
    // Switch pipeline: the FD4-IO reload phase the switch load walks, so a no-load explains itself.
    // reload_phase = 0 idle / 1 drain / 2 commit (+ committed one-shot); player_present +
    // menu_job_present (CSMenuMan+0x798 live in-world menu job) + stable_frames are the arm gate.
    {
        use er_telemetry_core::counters as swctr;
        use std::sync::atomic::Ordering as SwOrd;
        body.push_str(&format!(
            "  \"oracle_switch_reload_phase\": {},\n  \"oracle_switch_reload_drain_waits\": {},\n  \"oracle_switch_reload_committed\": {},\n  \"oracle_switch_b78_guard_standdowns\": {},\n  \"oracle_switch_player_present\": {},\n  \"oracle_switch_menu_job_present\": {},\n  \"oracle_switch_stable_frames\": {},\n  \"oracle_common_finalize_count\": {},\n  \"oracle_menu_window_finalize_guards\": {},\n  \"oracle_menu_window_finalize_last_window\": \"0x{:x}\",\n  \"oracle_outgoing_teardown_baseline\": {},\n  \"oracle_outgoing_teardown_done\": {},\n  \"oracle_outgoing_teardown_wait_ticks\": {},\n  \"oracle_outgoing_teardown_failsoft\": {},\n  \"oracle_worldreswait_gate_calls\": {},\n  \"oracle_worldreswait_hold_armed\": {},\n  \"oracle_worldreswait_hold_engaged\": {},\n  \"oracle_worldreswait_held_frames\": {},\n  \"oracle_worldreswait_released_on_settle\": {},\n  \"oracle_worldreswait_released_on_failsoft\": {},\n",
            swctr::SWITCH_RELOAD_FD4IO_PHASE.load(SwOrd::SeqCst),
            swctr::SWITCH_RELOAD_FD4IO_DRAIN_WAITS.load(SwOrd::SeqCst),
            swctr::SWITCH_RELOAD_FD4IO_COMMITTED.load(SwOrd::SeqCst),
            // Frames the b78 guard stood down because reload_phase was non-idle and fd4io owned
            // GameMan+0xb78 as the warp target.
            swctr::SWITCH_RELOAD_B78_GUARD_STANDDOWNS.load(SwOrd::SeqCst),
            swctr::SWITCH_ORACLE_PLAYER_PRESENT.load(SwOrd::SeqCst),
            swctr::SWITCH_ORACLE_MENU_JOB_PRESENT.load(SwOrd::SeqCst),
            swctr::SWITCH_ORACLE_STABLE_FRAMES.load(SwOrd::SeqCst),
            // Outgoing-world teardown (bd PHASE3-render-release-is-CommonFinalize):
            // common_finalize_count should rise by 1 per switch.
            swctr::COMMON_FINALIZE_CALLS.load(SwOrd::SeqCst),
            swctr::MENU_WINDOW_JOB_FINALIZE_GUARDS.load(SwOrd::SeqCst),
            swctr::MENU_WINDOW_JOB_FINALIZE_LAST_WINDOW.load(SwOrd::SeqCst),
            swctr::OUTGOING_TEARDOWN_BASELINE.load(SwOrd::SeqCst),
            swctr::OUTGOING_TEARDOWN_DONE.load(SwOrd::SeqCst),
            swctr::OUTGOING_TEARDOWN_WAIT_TICKS.load(SwOrd::SeqCst),
            swctr::OUTGOING_TEARDOWN_FAILSOFT.load(SwOrd::SeqCst),
            // WorldResWait streaming-settle hold: engaged==1 = residency reached while armed and the
            // release deferred; released_on_settle==1 = geometry settled; released_on_failsoft==1 =
            // the bounded cap released in place; held_frames = deferral length.
            swctr::WORLDRESWAIT_GATE_HOOK_CALLS.load(SwOrd::SeqCst),
            swctr::WORLDRESWAIT_HOLD_ARMED.load(SwOrd::SeqCst),
            swctr::WORLDRESWAIT_HOLD_ENGAGED.load(SwOrd::SeqCst),
            swctr::WORLDRESWAIT_HELD_FRAMES.load(SwOrd::SeqCst),
            swctr::WORLDRESWAIT_RELEASED_ON_SETTLE.load(SwOrd::SeqCst),
            swctr::WORLDRESWAIT_RELEASED_ON_FAILSOFT.load(SwOrd::SeqCst),
        ));
    }
    // Loading substep: CSSystemStep (global base+0x3d8c720 on 2.7.2.0 -> instance) drives the
    // boot/resource load; current_state (low 4 bytes at CS_SYSTEM_STEP_CURRENT_STATE_OFFSET,
    // requested_state the adjacent +4) names the subsystem waited on.
    //
    // The 21 labels are the game's step table: the static initializer at 0x1400b16f0 `memset`s a
    // 0x160-byte (22-slot) StepperFn array and fills 21 slots with `CSSystemStep::STEP_Init`,
    // `STEP_Init_forBootPhase1`, ... `STEP_Finish` in this order, in 1.16.2 (table 0x143d85760) and
    // 1.17 (table 0x143d897e0); class prefix dropped.
    {
        const CS_SYSTEM_STEP_GLOBAL_RVA: usize = er_game_base::rva::CS_SYSTEM_STEP_GLOBAL_RVA;
        const CS_SYSTEM_STEP_CURRENT_STATE_OFFSET: usize =
            er_game_base::rva::CS_SYSTEM_STEP_CURRENT_STATE_OFFSET;
        const SYSTEM_STEP_LABELS: [&str; 21] = [
            "Init",
            "InitBoot1",
            "WaitBoot1",
            "InitBoot2",
            "WaitBoot2",
            "InitBoot3",
            "WaitBoot3",
            "InitBoot4",
            "WaitBoot4",
            "InitBoot5",
            "WaitBoot5",
            "InitGameFlow",
            "WaitGameFlow",
            "FinishGameFlow",
            "WaitPreGraphics",
            "WaitGraphics",
            "WaitPad",
            "WaitRes",
            "WaitSound",
            "WaitFile",
            "Finish",
        ];
        let state = unsafe {
            crate::safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                CS_SYSTEM_STEP_GLOBAL_RVA,
                "CS_SYSTEM_STEP_GLOBAL_RVA",
            ))
        }
        .filter(|p| *p >= 0x10000)
        .and_then(|p| unsafe { crate::safe_read_usize(p + CS_SYSTEM_STEP_CURRENT_STATE_OFFSET) })
        .map(|v| v as u32 as i32);
        let (sv, sl) = match state {
            Some(v) if (0..=20).contains(&v) => (v, SYSTEM_STEP_LABELS[v as usize]),
            Some(v) => (v, "?"),
            None => (-2, "unresolved"),
        };
        body.push_str(&format!(
            "  \"oracle_system_step_state\": {sv},\n  \"oracle_system_step_label\": \"{sl}\",\n"
        ));
    }
    // Flip-timing oracle. CSFlipperImp singleton at base+0x4590b78 (2.7.2.0; same singleton
    // table as IoDevice/DELAY_DELETE/ACCEPT_BYTE). fixed_spf(+0x1c)=frame-time target,
    // task_delta(+0x268)=actual measured delta, mode_current(+0xc), use_dynamic_lock(+0x2c8).
    // Measured (bd decisive-reload-20fps-is-render-bound-not-throttle-syncinterval1-refresh4): on
    // 20fps reloads fixed_spf stays 0.0167 and use_dynamic_lock=0 while task_delta rises to 0.05,
    // with SyncInterval=1 and 4 refreshes/present: render-bound, not capped.
    {
        const CS_FLIPPER_SINGLETON_RVA: usize = er_game_base::rva::CS_FLIPPER_SINGLETON_RVA;
        let flipper = unsafe {
            crate::safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                CS_FLIPPER_SINGLETON_RVA,
                "CS_FLIPPER_SINGLETON_RVA",
            ))
        }
        .filter(|p| *p >= 0x10000)
        .unwrap_or(NULL_PTR);
        let read_flip_f32 = |off: usize| -> f32 {
            if flipper == NULL_PTR {
                -1.0
            } else {
                unsafe { crate::safe_read_usize(flipper + off) }
                    .map_or(-1.0, |v| f32::from_bits((v & 0xffff_ffff) as u32))
            }
        };
        let read_flip_i32 = |off: usize| -> i32 {
            if flipper == NULL_PTR {
                READ_FAIL_SENTINEL
            } else {
                unsafe { crate::safe_read_usize(flipper + off) }
                    .map_or(READ_FAIL_SENTINEL, |v| v as u32 as i32)
            }
        };
        const BYTE_MASK: i32 = 0xff;
        body.push_str(&format!(
            "  \"oracle_flip_fixed_spf\": {:.6},\n  \"oracle_flip_last_frame_time\": {:.6},\n  \"oracle_flip_task_delta\": {:.6},\n  \"oracle_flip_calc_fps\": {:.2},\n  \"oracle_flip_mode_current\": {},\n  \"oracle_flip_mode_initial\": {},\n  \"oracle_flip_vsync_interval\": {},\n  \"oracle_flip_use_dynamic_lock\": {},\n  \"oracle_flip_dynamic_fps_lock\": {:.2},\n  \"oracle_flip_dynamic_active\": {},\n",
            read_flip_f32(0x1c),
            read_flip_f32(0x264),
            read_flip_f32(0x268),
            read_flip_f32(0x2b8),
            read_flip_i32(0xc),
            read_flip_i32(0x8),
            read_flip_i32(0x18),
            read_flip_i32(0x2c8) & BYTE_MASK,
            read_flip_f32(0x2c4),
            read_flip_i32(0x2c9) & BYTE_MASK,
        ));
    }
    // Is the ER window the OS foreground (under Proton/Wine, Wine's foreground)?
    {
        let fg = crate::game_window_is_foreground();
        body.push_str(&format!("  \"oracle_window_foreground\": {fg},\n"));
    }
    // Microseconds inside the last original Present call: a present-block (tens of ms) vs a
    // per-frame work stall (present fast, frame still slow).
    {
        use std::sync::atomic::Ordering as PsOrd;
        let present_us = er_telemetry_core::counters::PRESENT_CALL_LAST_US.load(PsOrd::SeqCst);
        body.push_str(&format!("  \"oracle_present_call_us\": {present_us},\n"));
    }
    // Present cadence: sync_interval = the SyncInterval the game passes to Present (3 = every 3rd
    // vblank); refresh_per_present_x100 = refreshes/present from GetFrameStatistics (300 =
    // vsync-locked 1/3); qpc_delta_us = DXGI present-to-present spacing.
    {
        use std::sync::atomic::Ordering as PcOrd;
        let sync_interval =
            er_telemetry_core::counters::PRESENT_SYNC_INTERVAL_LAST.load(PcOrd::SeqCst) as i64;
        let refresh_x100 =
            er_telemetry_core::counters::PRESENT_REFRESH_PER_PRESENT_X100.load(PcOrd::SeqCst);
        let qpc_delta_us = er_telemetry_core::counters::PRESENT_QPC_DELTA_US.load(PcOrd::SeqCst);
        // Per-frame GPU-busy time from the injected D3D12 timestamp pair on the game queue;
        // samples/state tell "not live" from a real 0.
        let gpu_frame_us = er_telemetry_core::counters::GPU_FRAME_US_LAST.load(PcOrd::SeqCst);
        let gpu_frame_samples =
            er_telemetry_core::counters::GPU_FRAME_ORACLE_SAMPLES.load(PcOrd::SeqCst);
        let gpu_frame_state =
            er_telemetry_core::counters::GPU_FRAME_ORACLE_STATE.load(PcOrd::SeqCst);
        body.push_str(&format!(
            "  \"oracle_present_sync_interval\": {sync_interval},\n  \"oracle_present_refresh_per_present_x100\": {refresh_x100},\n  \"oracle_present_qpc_delta_us\": {qpc_delta_us},\n  \"oracle_gpu_frame_us\": {gpu_frame_us},\n  \"oracle_gpu_frame_samples\": {gpu_frame_samples},\n  \"oracle_gpu_frame_state\": {gpu_frame_state},\n"
        ));
    }
    // Composite duration and boot-view epoch: bv_epoch_live != current_epoch on a reload means the
    // boot-view composite never stopped for it.
    {
        use std::sync::atomic::Ordering as CoOrd;
        let composite_us = er_telemetry_core::counters::COMPOSITE_LAST_US.load(CoOrd::SeqCst);
        let bv_epoch = crate::constants::BOOT_VIEW_EPOCH_WORLD_LIVE.load(CoOrd::Relaxed);
        // `oracle_current_load_epoch` counts fresh deserializes committed by the switch machine
        // (the boot load does not count), a within-run slicing key; the load total is
        // `oracle_total_world_loads`.
        let cur_epoch =
            crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(CoOrd::SeqCst);
        body.push_str(&format!(
            "  \"oracle_composite_us\": {composite_us},\n  \"oracle_boot_view_epoch_live\": {bv_epoch},\n  \"oracle_current_load_epoch\": {cur_epoch},\n"
        ));
    }
    // DLL main game-task duration: our per-frame cost, as opposed to the game's.
    {
        use std::sync::atomic::Ordering as GtOrd;
        let gt_us = er_telemetry_core::counters::GAME_TASK_LAST_US.load(GtOrd::SeqCst);
        let bd_us = er_telemetry_core::counters::BUILD_DRIVER_LAST_US.load(GtOrd::SeqCst);
        body.push_str(&format!(
            "  \"oracle_game_task_us\": {gt_us},\n  \"oracle_build_driver_us\": {bd_us},\n"
        ));
    }
}
