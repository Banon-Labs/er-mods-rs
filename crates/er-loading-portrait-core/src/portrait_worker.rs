use crate::prelude::*;

// Portrait consume worker: the de-swizzle, mask, classify and publish (~17.5 ms/frame at
// 1542x1542) run here instead of on the render thread, which keeps the D3D12 resolve, copy and
// wait so the game RT is released synchronously.
//
// The worker touches only our staging buffers, plain Vecs and atomics/Mutexes, never a game
// pointer: every game-derived value is snapshotted into the job on the render thread. When it
// falls behind, the render thread drops frames rather than block.

/// A portrait frame handed to the consume worker: plain data only. The raw copy is in ring `slot`'s
/// staging buffers, which the worker maps and de-swizzles from this footprint metadata.
pub struct PortraitFrameJob {
    /// Ring slot the render thread copied into (the worker maps `RB_COH_CBUF[slot]`/`RB_COH_DBUF[slot]`,
    /// de-swizzles, then frees the slot).
    pub slot: usize,
    pub cw: u32,
    pub ch: u32,
    /// `DXGI_FORMAT.0` of the color RT (reconstructs the B/R-swap decision for the de-swizzle).
    pub cformat: u32,
    /// Color staging footprint: 256-aligned row pitch + total byte size.
    pub c_rowpitch: u32,
    pub c_total: u64,
    pub dw: u32,
    pub dh: u32,
    /// Depth staging footprint: row pitch + total byte size.
    pub d_rowpitch: u32,
    pub d_total: u64,
    pub rt_cand: usize,
    pub color_from_bundle: bool,
    pub incarnation: usize,
    /// Pipeline generation at submit; the consume discards the frame if a window reset bumped
    /// `PORTRAIT_PIPELINE_GEN` meanwhile.
    pub pipeline_gen: usize,
    /// Motion-log scalars snapshotted on the render thread.
    pub anim_t: f32,
    pub dt_cap: f32,
    pub dt_own: f32,
    pub scene_reg: u8,
}

/// Bounded (capacity 2) job channel to the consume worker; lazily created on first submit.
static PORTRAIT_JOB_TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<PortraitFrameJob>> =
    std::sync::OnceLock::new();
/// Lazy one-time worker spawn. Not done in DllMain -- spawning a thread touches the loader lock.
static PORTRAIT_WORKER_SPAWN: std::sync::Once = std::sync::Once::new();
/// In-flight consume jobs (decremented even on panic); `loading_portrait_window_reset` drains on it.
pub static PORTRAIT_JOB_INFLIGHT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// Jobs dropped because the bounded channel was full.
pub static PORTRAIT_JOB_DROPPED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Hand a portrait frame to the consume worker, spawning it on first call (not in DllMain). A full
/// channel drops the job.
pub fn portrait_worker_submit(job: PortraitFrameJob) {
    PORTRAIT_WORKER_SPAWN.call_once(|| {
        // Capacity == the ring size, and a job exists only for a claimed slot, so the ring applies
        // backpressure first; the drop path is a backstop.
        let (tx, rx) = std::sync::mpsc::sync_channel::<PortraitFrameJob>(RB_COH_RING);
        let _ = PORTRAIT_JOB_TX.set(tx);
        let _ = std::thread::Builder::new()
            .name("er-portrait-consume".into())
            .spawn(move || {
                for job in rx {
                    let slot = job.slot;
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        consume_portrait_frame(job);
                    }));
                    // Free the slot and the in-flight count even after a panic, so the ring never
                    // wedges (a panic leaks at most one Map ref on a process-lifetime buffer).
                    RB_COH_SLOT_STATE[slot].store(RB_SLOT_FREE, Ordering::SeqCst);
                    PORTRAIT_JOB_INFLIGHT.fetch_sub(1, Ordering::SeqCst);
                }
            });
    });
    let Some(tx) = PORTRAIT_JOB_TX.get() else {
        RB_COH_SLOT_STATE[job.slot].store(RB_SLOT_FREE, Ordering::SeqCst);
        return;
    };
    PORTRAIT_JOB_INFLIGHT.fetch_add(1, Ordering::SeqCst);
    if let Err(e) = tx.try_send(job) {
        let dropped = match e {
            std::sync::mpsc::TrySendError::Full(j) => j,
            std::sync::mpsc::TrySendError::Disconnected(j) => j,
        };
        RB_COH_SLOT_STATE[dropped.slot].store(RB_SLOT_FREE, Ordering::SeqCst);
        PORTRAIT_JOB_INFLIGHT.fetch_sub(1, Ordering::SeqCst);
        PORTRAIT_JOB_DROPPED.fetch_add(1, Ordering::SeqCst);
    }
}

/// Map ring `slot`'s staging buffers and de-swizzle them: color to packed RGBA8 (R/B swapped for
/// BGRA), depth to `Vec<f32>`. Map/Unmap is free-threaded and the buffers are ours, so this is legal
/// off the render thread. `None` on a map failure.
fn deswizzle_staged_slot(job: &PortraitFrameJob) -> Option<(Vec<u8>, Vec<f32>)> {
    let cb_raw = RB_COH_CBUF[job.slot].load(Ordering::SeqCst) as *mut c_void;
    let db_raw = RB_COH_DBUF[job.slot].load(Ordering::SeqCst) as *mut c_void;
    let (Some(cbuf), Some(dbuf)) = (
        unsafe { ID3D12Resource::from_raw_borrowed(&cb_raw) },
        unsafe { ID3D12Resource::from_raw_borrowed(&db_raw) },
    ) else {
        return None;
    };

    let color = {
        let read_range = D3D12_RANGE {
            Begin: 0,
            End: job.c_total as usize,
        };
        let mut mapped: *mut c_void = std::ptr::null_mut();
        unsafe { cbuf.Map(0, Some(&read_range), Some(&mut mapped)) }.ok()?;
        if mapped.is_null() {
            return None;
        }
        let w = job.cw as usize;
        let h = job.ch as usize;
        let row_pitch = job.c_rowpitch as usize;
        let out_row = w * RGBA8_BPP;
        let total = job.c_total as usize;
        let src = mapped as *const u8;
        let swap_rb = matches!(
            DXGI_FORMAT(job.cformat as i32),
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        );
        let mut out = vec![0u8; w * h * RGBA8_BPP];
        for y in 0..h {
            let row_off = y * row_pitch;
            if row_off >= total {
                break;
            }
            let avail = total - row_off;
            let copy_bytes = out_row.min(row_pitch).min(avail);
            let src_row = unsafe { src.add(row_off) };
            let dst_row = &mut out[y * out_row..y * out_row + copy_bytes];
            unsafe {
                std::ptr::copy_nonoverlapping(src_row, dst_row.as_mut_ptr(), copy_bytes);
            }
            if swap_rb {
                let texels = copy_bytes / RGBA8_BPP;
                for t in 0..texels {
                    dst_row.swap(t * RGBA8_BPP, t * RGBA8_BPP + 2);
                }
            }
        }
        let write_range = D3D12_RANGE { Begin: 0, End: 0 };
        unsafe { cbuf.Unmap(0, Some(&write_range)) };
        out
    };

    let depth = {
        let read_range = D3D12_RANGE {
            Begin: 0,
            End: job.d_total as usize,
        };
        let mut mapped: *mut c_void = std::ptr::null_mut();
        unsafe { dbuf.Map(0, Some(&read_range), Some(&mut mapped)) }.ok()?;
        if mapped.is_null() {
            return None;
        }
        let w = job.dw as usize;
        let h = job.dh as usize;
        let row_pitch = job.d_rowpitch as usize;
        let total = job.d_total as usize;
        let src = mapped as *const u8;
        let mut out = vec![0f32; w * h];
        for y in 0..h {
            let row_off = y * row_pitch;
            if row_off + w * 4 > total {
                break;
            }
            for x in 0..w {
                let b = unsafe { std::slice::from_raw_parts(src.add(row_off + x * 4), 4) };
                out[y * w + x] = f32::from_bits(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            }
        }
        let write_range = D3D12_RANGE { Begin: 0, End: 0 };
        unsafe { dbuf.Unmap(0, Some(&write_range)) };
        out
    };

    Some((color, depth))
}

/// Mask, classify and publish one portrait frame on the worker thread, from job fields only.
fn consume_portrait_frame(job: PortraitFrameJob) {
    let cw = job.cw;
    let ch = job.ch;
    let rt_cand = job.rt_cand;
    let color_from_bundle = job.color_from_bundle;
    let rb_deswizzle_t0 = std::time::Instant::now();
    let Some((mut cpx, depth)) = deswizzle_staged_slot(&job) else {
        return;
    };
    PORTRAIT_RB_DESWIZZLE_US_SUM.fetch_add(
        rb_deswizzle_t0.elapsed().as_micros() as usize,
        Ordering::SeqCst,
    );
    PROFILE_READBACK_SOME.fetch_add(1, Ordering::SeqCst);
    let is_checker = portrait_looks_like_checker(cw, ch, &cpx);
    if is_checker {
        PROFILE_READBACK_CHECKER.fetch_add(1, Ordering::SeqCst);
        if !PROFILE_CHECKER_DUMPED.swap(true, Ordering::SeqCst) {
            dump_portrait_rgba(103, cw, ch, &cpx);
        }
    } else if !color_from_bundle {
        // Scan-resolved content is never pinned or displayed.
        PROFILE_PUBLISH_SKIPPED_UNPAIRED.fetch_add(1, Ordering::SeqCst);
    }
    if !is_checker && color_from_bundle {
        // A window reset happened while this frame was in flight: discard it.
        if PORTRAIT_PIPELINE_GEN.load(Ordering::SeqCst) != job.pipeline_gen {
            return;
        }
        // Pin the confirmed head's content RT (bundle provenance only, or the pin could latch onto
        // a material buffer). A move after first latch means the RT was recreated.
        let prev = PROFILE_RT_PIN.swap(rt_cand, Ordering::SeqCst);
        if prev != 0 && prev != rt_cand {
            let n = PROFILE_RT_PIN_SWITCHES.fetch_add(1, Ordering::SeqCst);
            // A new model: recompute the mask, and drop the motion history (the one-off silhouette
            // diff is not animation).
            invalidate_portrait_depth_mask();
            if let Ok(mut g) = PORTRAIT_MOTION_PREV_PLANES.lock() {
                *g = None;
            }
            if n < 4 {
                append_autoload_debug(format_args!(
                    "live-feed: content-RT pin MOVED 0x{prev:x} -> 0x{rt_cand:x} -- new model, depth mask invalidated (switch #{})",
                    n + 1
                ));
            }
        }
        let nb = portrait_center_nonblack(cw, ch, &cpx);
        LOADING_BG_PORTRAIT_NONBLACK.store(nb as usize, Ordering::SeqCst);
        LOADING_BG_PORTRAIT_IS_CHECKER.store(0, Ordering::SeqCst);
        LOADING_BG_PORTRAIT_DIMS.store(((cw as usize) << 16) | (ch as usize), Ordering::SeqCst);
        // One-shot: RGBA at a background corner and the head center, and the frame's alpha range.
        {
            pub use er_telemetry_core::counters::ALPHA_DIAG_LOGGED;
            let w = cw as usize;
            let h = ch as usize;
            if w > 16
                && h > 16
                && cpx.len() >= w * h * 4
                && ALPHA_DIAG_LOGGED.swap(1, Ordering::SeqCst) == 0
            {
                let at = |x: usize, y: usize| {
                    let i = (y * w + x) * 4;
                    (cpx[i], cpx[i + 1], cpx[i + 2], cpx[i + 3])
                };
                let corner = at(8, 8);
                let center = at(w / 2, h / 2);
                let (mut amin, mut amax) = (255u8, 0u8);
                let mut y = 0;
                while y < h {
                    let mut x = 0;
                    while x < w {
                        let a = cpx[(y * w + x) * 4 + 3];
                        if a < amin {
                            amin = a;
                        }
                        if a > amax {
                            amax = a;
                        }
                        x += 37;
                    }
                    y += 37;
                }
                append_autoload_debug(format_args!(
                    "alpha-diag: {w}x{h} corner(bg) RGBA=({},{},{},{}) center(head) RGBA=({},{},{},{}) frame-alpha[min={amin} max={amax}]",
                    corner.0, corner.1, corner.2, corner.3, center.0, center.1, center.2, center.3
                ));
            }
        }
        // Depth-keyed background: the alpha-0 clear cannot key the RT, because the model submit
        // (0x1409eb100, 27-slot node array +0x28..+0x100) redraws the backdrop every frame.
        let rb_mask_t0 = std::time::Instant::now();
        apply_depth_alpha_key(
            &depth,
            job.dw as usize,
            job.dh as usize,
            job.incarnation,
            cw,
            ch,
            &mut cpx,
        );
        PORTRAIT_RB_MASK_US_SUM
            .fetch_add(rb_mask_t0.elapsed().as_micros() as usize, Ordering::SeqCst);
        PORTRAIT_RB_MASK_COUNT.fetch_add(1, Ordering::SeqCst);
        // Motion and flicker metrics, before the publish moves `cpx` (see
        // `PORTRAIT_MOTION_METRIC_LAST`).
        {
            const GW: usize = 32;
            let (w, h) = (cw as usize, ch as usize);
            if w >= GW && h >= GW && cpx.len() >= w * h * 4 {
                let mut alpha = vec![0u8; GW * GW];
                let mut luma = vec![0u8; GW * GW];
                let mut transparent_cells = 0usize;
                for gy in 0..GW {
                    for gx in 0..GW {
                        let p = ((gy * h / GW) * w + gx * w / GW) * 4;
                        let l =
                            (cpx[p] as u32 * 30 + cpx[p + 1] as u32 * 59 + cpx[p + 2] as u32 * 11)
                                / 100;
                        luma[gy * GW + gx] = l as u8;
                        let a = cpx[p + 3];
                        alpha[gy * GW + gx] = a;
                        if a < 128 {
                            transparent_cells += 1;
                        }
                    }
                }
                let keyed = transparent_cells > 0;
                let mad = |a: &[u8], b: &[u8]| {
                    let sum: u64 = a
                        .iter()
                        .zip(b.iter())
                        .map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs() as u64)
                        .sum();
                    (sum * 1000 / a.len() as u64) as usize
                };
                if let Ok(mut prev) = PORTRAIT_MOTION_PREV_PLANES.lock() {
                    if let Some((pa, pl, pkeyed)) = prev.as_ref() {
                        let flicker = mad(pl, &luma);
                        PORTRAIT_LUMA_FLICKER_LAST.store(flicker, Ordering::SeqCst);
                        PORTRAIT_LUMA_FLICKER_MAX.fetch_max(flicker, Ordering::SeqCst);
                        if keyed && *pkeyed {
                            let motion = mad(pa, &alpha);
                            PORTRAIT_MOTION_METRIC_LAST.store(motion, Ordering::SeqCst);
                            PORTRAIT_MOTION_METRIC_MAX.fetch_max(motion, Ordering::SeqCst);
                        }
                    }
                    *prev = Some((alpha, luma, keyed));
                }
                // ~1 line/s: motion vs flicker, the anim entry's clock (entry = *(X+8) +
                // (handle&0xffff)*0x68, time f32 @ +0x54), the update task's dt (*(td+8); 0 freezes
                // the anim) and the offscreen scene-registered bit (off+0x58).
                pub use er_telemetry_core::counters::MOTION_LOG_TICKS;
                let n = MOTION_LOG_TICKS.fetch_add(1, Ordering::SeqCst);
                if n.is_multiple_of(60) {
                    let anim_t = job.anim_t;
                    let dt = job.dt_cap;
                    let dt_own = job.dt_own;
                    let scene_reg = job.scene_reg;
                    append_autoload_debug(format_args!(
                        "portrait-motion[t{n}]: alpha_motion last={} max={} luma_flicker last={} max={} keyed={keyed} anim_t={anim_t:.3} dt_cap={dt:.4} dt_own={dt_own:.4} scene_reg={scene_reg}",
                        PORTRAIT_MOTION_METRIC_LAST.load(Ordering::SeqCst),
                        PORTRAIT_MOTION_METRIC_MAX.load(Ordering::SeqCst),
                        PORTRAIT_LUMA_FLICKER_LAST.load(Ordering::SeqCst),
                        PORTRAIT_LUMA_FLICKER_MAX.load(Ordering::SeqCst),
                    ));
                }
            }
        }
        // Publish only frames whose mask cut at least the floor share; the bridge holds the last
        // masked head meanwhile. "Any transparent pixel" let a 99%-opaque frame through. The
        // 0 < share < floor band counts as lowmask.
        let total_px = (cpx.len() / 4).max(1);
        let transparent_px = cpx
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] < 128)
            .count();
        let share_pct = transparent_px * 100 / total_px;
        let keyed = share_pct >= PORTRAIT_MIN_TRANSPARENT_PCT;
        let partial_mask = !keyed && transparent_px > 0;
        // The two sides of the floor per window.
        if keyed {
            PROFILE_PUBLISH_SHARE_MIN.fetch_min(share_pct, Ordering::SeqCst);
        } else if partial_mask {
            PROFILE_LOWMASK_SHARE_MAX.fetch_max(share_pct, Ordering::SeqCst);
        }
        // Tear gate (see `PROFILE_TEAR_SCORE_THRESHOLD`).
        let tear = portrait_tear_score(&cpx, cw as usize, ch as usize);
        PROFILE_TEAR_SCORE_LAST.store(tear, Ordering::SeqCst);
        PROFILE_TEAR_SCORE_MAX.fetch_max(tear, Ordering::SeqCst);
        // Adaptive limit: textured characters score ~39-40 on every honest frame (runs 6-7), so the
        // baseline is an EMA of accepted frames, reset per window. The first frame is capped at 5x
        // the threshold; after that 2*EMA+1 admits honest steps (tear ~20 over an EMA of ~9) and
        // still rejects real tears near 80 over a textured EMA of ~39.
        let ema = PROFILE_TEAR_EMA.load(Ordering::SeqCst);
        let tear_limit = if ema == 0 {
            PROFILE_TEAR_SCORE_THRESHOLD * 5
        } else {
            (PROFILE_TEAR_SCORE_THRESHOLD * 2).max(ema * 2 + 1)
        };
        let clean = tear <= tear_limit;
        if clean {
            let next = if ema == 0 {
                tear.max(1)
            } else {
                (ema * 7 + tear.max(1)).div_ceil(8)
            };
            PROFILE_TEAR_EMA.store(next, Ordering::SeqCst);
        }
        // Where the mask cut: this frame's mask/head IoU must clear the gross-mismatch bar.
        let iou_ok =
            crate::PROFILE_MASK_HEAD_IOU_LAST.load(Ordering::SeqCst) >= crate::MASK_HEAD_IOU_MIN;
        if keyed && clean && iou_ok {
            PROFILE_TEAR_SCORE_CLEAN_MIN.fetch_min(tear, Ordering::SeqCst);
            PROFILE_PUBLISH_CLEAN.fetch_add(1, Ordering::SeqCst);
            PROFILE_PUBLISH_CLEAN_WINDOW.fetch_add(1, Ordering::SeqCst);
            // The last moment the head changed, for `frozen_before_cover_stop_ms`.
            er_telemetry_core::counters::PORTRAIT_LAST_PUBLISH_MS.store(
                crate::host::boot_view_epoch_ms().max(1) as usize,
                Ordering::SeqCst,
            );
            // Display-frame index of this window's first publish.
            let _ = PROFILE_WINDOW_FIRST_KEYED_DISPLAY.compare_exchange(
                usize::MAX,
                PROFILE_DISPLAY_FRAMES_WINDOW.load(Ordering::SeqCst),
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            // Readiness gate: hold back neutral and too-small transients (Bug A/B).
            if note_ls_portrait_capture(cw, ch, &cpx) {
                publish_portrait_rgba(cw, ch, cpx);
                // Identity tag, copied from what the build kick stamped (the generation guard keeps
                // it in this window).
                LS_PORTRAIT_PUBLISHED_SLOT.store(
                    PORTRAIT_KICK_SLOT_KEY.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
                LS_PORTRAIT_PUBLISHED_NAME_HASH.store(
                    PORTRAIT_TARGET_NAME_HASH.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
                // The first publish after a switch confirm consumes its timestamp.
                let confirm_ms = PORTRAIT_CONFIRM_MS.swap(0, Ordering::SeqCst);
                if confirm_ms != 0 {
                    let now_ms = boot_view_epoch_ms().max(1) as usize;
                    let latency_ms = now_ms.saturating_sub(confirm_ms);
                    PORTRAIT_CONFIRM_TO_PUBLISH_MS_LAST.store(latency_ms, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "loading-portrait: confirm->publish latency {latency_ms}ms (version={}, slot_tag={}, name_hash=0x{:x})",
                        LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst),
                        LS_PORTRAIT_PUBLISHED_SLOT.load(Ordering::SeqCst),
                        LS_PORTRAIT_PUBLISHED_NAME_HASH.load(Ordering::SeqCst),
                    ));
                }
                PROFILE_BAKE_RGBA_CAPTURED.store(1, Ordering::SeqCst);
                PROFILE_HAVE_KEYED_FRAME.store(1, Ordering::SeqCst);
                loading_portrait_bridge_hold_superseded_by_publish();
                if PROFILE_LIVE_FEED_LOGGED.swap(1, Ordering::SeqCst) == 0 {
                    append_autoload_debug(format_args!(
                        "live-feed: published built RT content {cw}x{ch} (real head, !checker, keyed, clean tear={tear}, target-only) -> overlay (version bump)"
                    ));
                }
            } // end readiness gate (reject neutral/too-small transients)
            PORTRAIT_LAST_SKIP_CLASS.store(0, Ordering::SeqCst);
        } else if keyed && clean {
            // Cut enough, in the wrong place.
            PROFILE_PUBLISH_SKIPPED_BADIOU.fetch_add(1, Ordering::SeqCst);
            PORTRAIT_LAST_SKIP_CLASS.store(3, Ordering::SeqCst);
        } else if keyed {
            // Keyed but torn. In run autostep10m 1957 frames published and one tore (tear=80).
            let n = PROFILE_PUBLISH_SKIPPED_TORN.fetch_add(1, Ordering::SeqCst);
            PORTRAIT_LAST_SKIP_CLASS.store(1, Ordering::SeqCst);
            if n.is_multiple_of(64) {
                append_autoload_debug(format_args!(
                    "portrait-tear: skipped torn keyed frame tear={tear} > limit={tear_limit} (ema={ema}, max={}, #torn={})",
                    PROFILE_TEAR_SCORE_MAX.load(Ordering::SeqCst),
                    n + 1
                ));
            }
        } else if partial_mask {
            // A mask that cuts under the floor.
            PROFILE_PUBLISH_SKIPPED_LOWMASK.fetch_add(1, Ordering::SeqCst);
            PORTRAIT_LAST_SKIP_CLASS.store(4, Ordering::SeqCst);
        } else {
            PROFILE_PUBLISH_SKIPPED_UNKEYED.fetch_add(1, Ordering::SeqCst);
            PORTRAIT_LAST_SKIP_CLASS.store(2, Ordering::SeqCst);
        }
    }
}
