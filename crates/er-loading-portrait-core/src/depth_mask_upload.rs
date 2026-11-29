use crate::prelude::*;

/// Depth-keyed transparent background: set alpha to 0 on every background pixel of `cpx` (the RGBA8
/// about to be published, mutated in place). The portrait depth is bimodal: the model and the dark
/// IBL surround, separated by an empty gap. The threshold goes in the widest gap and the cluster
/// holding the color-classified head is kept, which is independent of the engine's Z direction and
/// of where the head sits. Every uncertainty fails open (fully opaque). Drives the
/// `oracle_depth_key_*` counters.
pub fn apply_depth_alpha_key(
    depth: &[f32],
    dw: usize,
    dh: usize,
    incarnation: usize,
    w: u32,
    h: u32,
    cpx: &mut [u8],
) {
    let w = w as usize;
    let h = h as usize;
    if cpx.len() < w * h * 4 {
        return;
    }
    // Recompute from this frame's depth; on a dead frame (depth read back cleared, no gap) reuse the
    // cached mask.
    let fresh = compute_depth_mask(depth, dw, dh, w, h, cpx);
    let mask = if let Some(m) = fresh {
        DEPTH_KEY_FRESH.fetch_add(1, Ordering::SeqCst);
        // Tagged with this frame's incarnation (snapshotted on the render thread), not a live read.
        LAST_DEPTH_MASK_INCARNATION.store(incarnation, Ordering::SeqCst);
        if let Ok(mut g) = LAST_DEPTH_MASK.lock() {
            *g = Some((w, h, m.clone()));
        }
        Some(m)
    } else {
        let reused = LAST_DEPTH_MASK.lock().ok().and_then(|g| match g.as_ref() {
            Some((cw, ch, m)) if *cw == w && *ch == h => Some(m.clone()),
            _ => None,
        });
        if reused.is_some() {
            // A cached mask from another incarnation is the previous character's silhouette.
            let cur = incarnation;
            let cached = LAST_DEPTH_MASK_INCARNATION.load(Ordering::SeqCst);
            if cur != 0 && cached != 0 && cur != cached {
                let n = PROFILE_MASK_STALE_REUSE.fetch_add(1, Ordering::SeqCst);
                if PROFILE_MASK_STALE_REUSE_LOGGED.swap(1, Ordering::SeqCst) == 0 {
                    append_autoload_debug(format_args!(
                        "MASK-STALE-REUSE-DESYNC: reusing depth mask from portrait incarnation {cached} on incarnation {cur} (prior character's silhouette on the new head) -- #{}",
                        n + 1
                    ));
                    // Abort only during the System-Quit repro diagnostic, never in a player session.
                    if system_quit_repro_enabled() {
                        append_autoload_debug(format_args!(
                            "MASK-STALE-REUSE-DESYNC: FAIL-FAST abort() (repro diagnostic stop)"
                        ));
                        std::process::abort();
                    }
                }
            }
        }
        reused
    };
    // No fresh gap and no cache yet: fail open (opaque).
    let Some(mask) = mask else {
        return;
    };
    let mut masked = 0usize;
    for i in 0..(w * h) {
        if mask[i] != 0 {
            cpx[i * 4 + 3] = 0;
            masked += 1;
        }
    }
    if masked > 0 {
        DEPTH_KEY_APPLIED.fetch_add(1, Ordering::SeqCst);
        DEPTH_KEY_BG_PCT.store(masked * 100 / (w * h), Ordering::SeqCst);
        let iou = mask_head_iou(&mask, cpx, w, h);
        PROFILE_MASK_HEAD_IOU_LAST.store(iou, Ordering::SeqCst);
        if iou < MASK_HEAD_IOU_MIN {
            let streak = PROFILE_MASK_HEAD_MISMATCH_STREAK.fetch_add(1, Ordering::SeqCst) + 1;
            PROFILE_MASK_HEAD_MISMATCH_TOTAL.fetch_add(1, Ordering::SeqCst);
            if streak == 1 || streak.is_multiple_of(16) {
                append_autoload_debug(format_args!(
                    "MASK-HEAD-MISMATCH: IoU={iou}% < {MASK_HEAD_IOU_MIN}% (kept cutout vs colour head) streak={streak} -- fresh-but-wrong depth silhouette on this head"
                ));
            }
            // Abort only on a sustained streak (a transient glitch is a few frames), during the repro.
            if streak >= MASK_HEAD_ABORT_STREAK && system_quit_repro_enabled() {
                append_autoload_debug(format_args!(
                    "MASK-HEAD-MISMATCH: FAIL-FAST abort() after {streak} sustained mismatch frames (IoU={iou}%) -- repro diagnostic stop"
                ));
                std::process::abort();
            }
        } else {
            PROFILE_MASK_HEAD_MISMATCH_STREAK.store(0, Ordering::SeqCst);
        }
    }
}

/// A pixel is "head" when its sum-abs channel distance (0..765) from the corner background color
/// exceeds this. Shared by `mask_head_iou` and `color_head_median_depth`, so the mask is chosen by
/// the criterion it is scored against.
const FG_DIST: i32 = 90;

/// Mean RGB of the four 8x8 corner patches, the backdrop color reference. `None` on degenerate dims.
fn corner_bg_rgb(cpx: &[u8], w: usize, h: usize) -> Option<(i32, i32, i32)> {
    if w < 16 || h < 16 || cpx.len() < w * h * 4 {
        return None;
    }
    let (mut br, mut bgc, mut bb, mut bn) = (0u64, 0u64, 0u64, 0u64);
    for &(ox, oy) in &[(0usize, 0usize), (w - 8, 0), (0, h - 8), (w - 8, h - 8)] {
        for yy in oy..oy + 8 {
            for xx in ox..ox + 8 {
                let p = (yy * w + xx) * 4;
                br += cpx[p] as u64;
                bgc += cpx[p + 1] as u64;
                bb += cpx[p + 2] as u64;
                bn += 1;
            }
        }
    }
    if bn == 0 {
        return None;
    }
    Some(((br / bn) as i32, (bgc / bn) as i32, (bb / bn) as i32))
}

/// Median depth of the color-head pixels (subsampled by 2), `compute_depth_mask`'s foreground
/// reference: a majority vote of the head's own pixels, wherever the head sits (a central patch
/// missed it for one pose, IoU=14%). `None` under ~1% of the frame; the caller then uses the
/// central patch.
fn color_head_median_depth(depth: &[f32], cpx: &[u8], w: usize, h: usize) -> Option<f32> {
    if depth.len() < w * h {
        return None;
    }
    let (br, bgc, bb) = corner_bg_rgb(cpx, w, h)?;
    let mut head_depths: Vec<f32> = Vec::new();
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let i = y * w + x;
            let p = i * 4;
            let dist = (cpx[p] as i32 - br).abs()
                + (cpx[p + 1] as i32 - bgc).abs()
                + (cpx[p + 2] as i32 - bb).abs();
            if dist > FG_DIST {
                let d = depth[i];
                if d.is_finite() {
                    head_depths.push(d);
                }
            }
            x += 2;
        }
        y += 2;
    }
    // Samples cover 1/4 of the frame, so w*h/400 samples ~= a head filling 1% of it.
    if head_depths.len() < ((w * h) / 400).max(1) {
        return None;
    }
    let mid = head_depths.len() / 2;
    let (_, med, _) = head_depths.select_nth_unstable_by(mid, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    Some(*med)
}

/// Mask/head coherence (0..100): the kept region (mask == 0) against the color head. Low when a
/// wrong depth silhouette is applied. Subsampled by 2; 100 on degenerate input.
///
/// A dark character on the dark backdrop clears FG_DIST on only a sliver (2.6% of the frame vs a
/// 19% kept cluster), capping even a perfect mask's IoU near 14%. When the best possible IoU
/// (min/max of the class sizes) cannot clear the bar with headroom, it scores coverage instead
/// (kept ∩ head / head). Coverage >= IoU, wrong-side masks score ~0 either way, and a near-empty
/// head falls back to IoU.
fn mask_head_iou(mask: &[u8], cpx: &[u8], w: usize, h: usize) -> usize {
    if mask.len() < w * h {
        return 100;
    }
    let Some((br, bgc, bb)) = corner_bg_rgb(cpx, w, h) else {
        return 100;
    };
    let (mut inter, mut union) = (0u64, 0u64);
    let (mut head_n, mut kept_n, mut samples) = (0u64, 0u64, 0u64);
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let i = y * w + x;
            let p = i * 4;
            let kept = mask[i] == 0; // mask==1 => background/cut; ==0 => keep (the cutout foreground)
            let dist = (cpx[p] as i32 - br).abs()
                + (cpx[p + 1] as i32 - bgc).abs()
                + (cpx[p + 2] as i32 - bb).abs();
            let head = dist > FG_DIST;
            samples += 1;
            if head {
                head_n += 1;
            }
            if kept {
                kept_n += 1;
            }
            if kept || head {
                union += 1;
                if kept && head {
                    inter += 1;
                }
            }
            x += 2;
        }
        y += 1;
    }
    if union == 0 {
        return 100;
    }
    let iou = (inter * 100 / union) as usize;
    // Coverage regime below 2x the bar, and only for a head of >= ~0.05% of the frame (an all-dark
    // frame would otherwise score 100).
    let ceiling = (head_n.min(kept_n) * 100 / head_n.max(kept_n).max(1)) as usize;
    let head_floor = (samples / 2000).max(1);
    if ceiling < MASK_HEAD_IOU_MIN * 2 && head_n >= head_floor {
        (inter * 100 / head_n) as usize
    } else {
        iou
    }
}

/// Per-pixel background mask (1 = cut, 0 = keep) from the bimodal-gap threshold. `depth` and `cpx`
/// come from the same GPU submission, so the color head lines up with the depth. `None` when there
/// is no separable gap (the caller reuses the cached mask).
fn compute_depth_mask(
    depth: &[f32],
    dw: usize,
    dh: usize,
    w: usize,
    h: usize,
    cpx: &[u8],
) -> Option<Vec<u8>> {
    if dw != w || dh != h || depth.len() < w * h {
        if DEPTH_KEY_NOGAP_LOGGED.swap(1, Ordering::SeqCst) == 0 {
            append_autoload_debug(format_args!(
                "depth-key: SKIP dims-mismatch color={w}x{h} depth={dw}x{dh} depthlen={}",
                depth.len()
            ));
        }
        return None;
    }
    let idx = |x: usize, y: usize| y * w + x;
    let mut dmin = f32::INFINITY;
    let mut dmax = f32::NEG_INFINITY;
    for &d in depth.iter().take(w * h) {
        if d.is_finite() {
            dmin = dmin.min(d);
            dmax = dmax.max(d);
        }
    }
    let range = dmax - dmin;

    // The cluster holding the color head's median depth is kept; the central patch is the fallback.
    let (fg_ref, fg_src) = match color_head_median_depth(depth, cpx, w, h) {
        Some(d) => (d, "colorhead"),
        None => {
            let cr = (w.min(h) / 16).max(2);
            let (cx, cy) = (w / 2, h / 2);
            let mut cpatch: Vec<f32> = Vec::new();
            let mut yy = cy.saturating_sub(cr);
            while yy <= (cy + cr).min(h.saturating_sub(1)) {
                let mut xx = cx.saturating_sub(cr);
                while xx <= (cx + cr).min(w.saturating_sub(1)) {
                    let d = depth[idx(xx, yy)];
                    if d.is_finite() {
                        cpatch.push(d);
                    }
                    xx += 1;
                }
                yy += 1;
            }
            cpatch.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let center = if cpatch.is_empty() {
                f32::NAN
            } else {
                cpatch[cpatch.len() / 2]
            };
            (center, "centerpatch")
        }
    };

    // The threshold is the midpoint of the widest run of near-empty bins over [dmin, dmax].
    const NB: usize = 128;
    let mut hist = [0u32; NB];
    if range > 0.0 {
        for &d in depth.iter().take(w * h) {
            if d.is_finite() {
                let bi = ((((d - dmin) / range) * NB as f32) as isize).clamp(0, NB as isize - 1);
                hist[bi as usize] += 1;
            }
        }
    }
    // A bin is "empty" if it holds < ~0.05% of the frame (tolerates a few depth-edge stragglers).
    let empty_thresh = ((w * h) / 2000).max(1) as u32;
    let (mut best_lo, mut best_len) = (0usize, 0usize);
    let (mut cur_lo, mut cur_len) = (0usize, 0usize);
    for (b, &count) in hist.iter().enumerate() {
        if count <= empty_thresh {
            if cur_len == 0 {
                cur_lo = b;
            }
            cur_len += 1;
            if cur_len > best_len {
                best_len = cur_len;
                best_lo = cur_lo;
            }
        } else {
            cur_len = 0;
        }
    }
    let gap_mid_bin = best_lo as f32 + best_len as f32 * 0.5;
    let threshold = dmin + (gap_mid_bin / NB as f32) * range;
    // A real gap is >= ~4% of the range; a unimodal depth would slice the head.
    let have_gap = range > 0.0 && (best_len as f32 / NB as f32) >= 0.04 && fg_ref.is_finite();
    let keep_high = fg_ref > threshold;
    let mut mask = vec![0u8; w * h];
    let mut masked = 0usize;
    if have_gap {
        for i in 0..(w * h) {
            let d = depth[i];
            let is_bg = if keep_high {
                d < threshold
            } else {
                d > threshold
            };
            if is_bg {
                mask[i] = 1;
                masked += 1;
            }
        }
    }
    // A fresh mask cutting under the publish floor is rejected, so it never poisons the cache that
    // gapless frames reuse.
    let share_pct = masked * 100 / (w * h).max(1);
    let degenerate = !have_gap || share_pct < PORTRAIT_MIN_TRANSPARENT_PCT;
    let first_diag = DEPTH_KEY_DIAG_LOGGED.swap(1, Ordering::SeqCst) == 0;
    let deg_n = if degenerate {
        DEPTH_KEY_DEGENERATE.fetch_add(1, Ordering::SeqCst)
    } else {
        0
    };
    // Logged at the first mask, then throttled on degenerate frames.
    if first_diag || (degenerate && deg_n % 64 == 0) {
        let inset = (w.min(h) / 32).max(2);
        let (tl, tr, bl, br) = (
            depth[idx(inset, inset)],
            depth[idx(w - 1 - inset, inset)],
            depth[idx(inset, h - 1 - inset)],
            depth[idx(w - 1 - inset, h - 1 - inset)],
        );
        append_autoload_debug(format_args!(
            "depth-key: {w}x{h} min={dmin} max={dmax} fgref={fg_ref} fgsrc={fg_src} corners[tl={tl} tr={tr} bl={bl} br={br}] gap[bins {best_lo}..+{best_len}/{NB}] thr={threshold} keep_high={keep_high} have_gap={have_gap} masked={masked}/{} ({share_pct}%) degenerate={degenerate} deg_n={deg_n}",
            w * h,
        ));
    }
    if !degenerate {
        return Some(mask);
    }
    // Second pass: some scenes put backdrop geometry just behind the head (box ~0.0199 vs head
    // ~0.0210) plus a sliver of cleared depth (dmin = 0), so the widest gap is cleared..geometry and
    // the cut is ~0%. Excluding the bit-exact extremes (the clear planes) and re-binning the interior
    // makes the head/backdrop gap dominant; the extremes are then classified by that threshold.
    if range > 0.0 && fg_ref.is_finite() {
        let dmin_bits = dmin.to_bits();
        let dmax_bits = dmax.to_bits();
        let interior =
            |d: f32| d.is_finite() && d.to_bits() != dmin_bits && d.to_bits() != dmax_bits;
        let mut imin = f32::INFINITY;
        let mut imax = f32::NEG_INFINITY;
        for &d in depth.iter().take(w * h) {
            if interior(d) {
                imin = imin.min(d);
                imax = imax.max(d);
            }
        }
        let irange = imax - imin;
        if irange > 0.0 {
            let mut hist2 = [0u32; NB];
            for &d in depth.iter().take(w * h) {
                if interior(d) {
                    let bi =
                        ((((d - imin) / irange) * NB as f32) as isize).clamp(0, NB as isize - 1);
                    hist2[bi as usize] += 1;
                }
            }
            // A valley, not an empty run: the body fills intermediate depths (run 7). Bins <= 0.5%
            // of the frame count as low; the run must span >= 2% of bins.
            let low_thresh = ((w * h) / 200).max(1) as u32;
            let (mut b_lo, mut b_len) = (0usize, 0usize);
            let (mut c_lo, mut c_len) = (0usize, 0usize);
            for (b, &count) in hist2.iter().enumerate() {
                if count <= low_thresh {
                    if c_len == 0 {
                        c_lo = b;
                    }
                    c_len += 1;
                    if c_len > b_len {
                        b_len = c_len;
                        b_lo = c_lo;
                    }
                } else {
                    c_len = 0;
                }
            }
            let thr2 = imin + ((b_lo as f32 + b_len as f32 * 0.5) / NB as f32) * irange;
            if (b_len as f32 / NB as f32) >= 0.02 {
                let keep_high2 = fg_ref > thr2;
                let mut mask2 = vec![0u8; w * h];
                let mut masked2 = 0usize;
                for i in 0..(w * h) {
                    let d = depth[i];
                    let is_bg = if keep_high2 { d < thr2 } else { d > thr2 };
                    if is_bg {
                        mask2[i] = 1;
                        masked2 += 1;
                    }
                }
                let share2 = masked2 * 100 / (w * h).max(1);
                if share2 >= PORTRAIT_MIN_TRANSPARENT_PCT {
                    let n = DEPTH_KEY_SECOND_PASS.fetch_add(1, Ordering::SeqCst);
                    if n.is_multiple_of(64) {
                        append_autoload_debug(format_args!(
                            "depth-key: SECOND-PASS recovered mask -- interior[{imin},{imax}] gap[bins {b_lo}..+{b_len}/{NB}] thr={thr2} keep_high={keep_high2} masked={share2}% (first pass degenerate: clear-plane extremes excluded)"
                        ));
                    }
                    return Some(mask2);
                }
            }
            // Once per run when the valley pass fails: the interior histogram's nonzero runs.
            if DEPTH_KEY_HIST_DUMPED.swap(1, Ordering::SeqCst) == 0 {
                let mut runs = String::new();
                let mut b = 0usize;
                while b < NB {
                    if hist2[b] > 0 {
                        let lo = b;
                        let mut px = 0u64;
                        while b < NB && hist2[b] > 0 {
                            px += hist2[b] as u64;
                            b += 1;
                        }
                        runs.push_str(&format!(" [{lo}..{}]={px}", b - 1));
                    } else {
                        b += 1;
                    }
                }
                append_autoload_debug(format_args!(
                    "depth-key: VALLEY-FAIL interior[{imin},{imax}] low_thresh={low_thresh} nonzero-runs:{runs}"
                ));
            }
        }
    }
    None
}

/// CopyResource the offscreen RT behind `src_gpu_child` into the SRV behind `dst_gpu_child`
/// (offscreen+0x10's CSGxTexture, what the forge binds and GFx samples): the engine's own resolve
/// almost never fires after Continue. True on a completed copy or when src == dst. Uses our own
/// queue; the game's resources are borrowed, never released.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`], for both nests.
pub unsafe fn copy_offscreen_rt_to_srv(src_gpu_child: usize, dst_gpu_child: usize) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        copy_offscreen_rt_to_srv_inner(src_gpu_child, dst_gpu_child)
    }))
    .unwrap_or(false)
}

unsafe fn copy_offscreen_rt_to_srv_inner(src_gpu_child: usize, dst_gpu_child: usize) -> bool {
    // The SRV first, from its own single-texture nest; the source then excludes it.
    let Some((dst, dst_v)) = (unsafe { find_d3d12_resource_ex(dst_gpu_child, 0, false, 0) }) else {
        return false;
    };
    // The pinned content RT, the same texture the display publishes.
    let rt_pin = PROFILE_RT_PIN.load(Ordering::SeqCst);
    let Some((src, _src_v)) =
        (unsafe { find_d3d12_resource_ex(src_gpu_child, dst_v, false, rt_pin) })
    else {
        return false;
    };
    // CopyResource requires identical dimensions + format.
    let sd: D3D12_RESOURCE_DESC = unsafe { src.GetDesc() };
    let dd: D3D12_RESOURCE_DESC = unsafe { dst.GetDesc() };
    // First few calls: are src and dst distinct, with matching descs?
    if PROFILE_RT_SRV_COPY_DIAGGED.fetch_add(1, Ordering::SeqCst) < 6 {
        append_autoload_debug(format_args!(
            "rt-srv-copy-diag: src=0x{:x} dst=0x{:x} same={} src_dims={}x{} fmt={} dst_dims={}x{} fmt={}",
            src.as_raw() as usize,
            dst.as_raw() as usize,
            (src.as_raw() == dst.as_raw()) as u8,
            sd.Width,
            sd.Height,
            sd.Format.0,
            dd.Width,
            dd.Height,
            dd.Format.0,
        ));
    }
    if src.as_raw() == dst.as_raw() {
        return true;
    }
    if sd.Width != dd.Width || sd.Height != dd.Height || sd.Format != dd.Format {
        return false;
    }
    let mut device_opt: Option<ID3D12Device> = None;
    if unsafe { src.GetDevice(&mut device_opt) }.is_err() {
        return false;
    }
    let Some(device) = device_opt else {
        return false;
    };
    let queue_desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        Priority: 0,
        Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
        NodeMask: 0,
    };
    let Ok(queue) = (unsafe { device.CreateCommandQueue::<ID3D12CommandQueue>(&queue_desc) })
    else {
        return false;
    };
    let Ok(allocator) = (unsafe {
        device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT)
    }) else {
        return false;
    };
    let Ok(list) = (unsafe {
        device.CreateCommandList::<_, _, ID3D12GraphicsCommandList>(
            0,
            D3D12_COMMAND_LIST_TYPE_DIRECT,
            &allocator,
            None,
        )
    }) else {
        return false;
    };
    // src (RT): Common -> COPY_SOURCE; dst (SRV): Common -> COPY_DEST; copy; both back to common.
    unsafe {
        record_transition(
            &list,
            &src,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )
    };
    unsafe {
        record_transition(
            &list,
            &dst,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )
    };
    unsafe { list.CopyResource(&dst, &src) };
    unsafe {
        record_transition(
            &list,
            &src,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        )
    };
    unsafe {
        record_transition(
            &list,
            &dst,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COMMON,
        )
    };
    if unsafe { list.Close() }.is_err() {
        return false;
    }
    let Ok(base_list) = list.cast::<ID3D12CommandList>() else {
        return false;
    };
    unsafe { queue.ExecuteCommandLists(&[Some(base_list)]) };
    let Ok(fence) = (unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }) else {
        return false;
    };
    if unsafe { queue.Signal(&fence, READBACK_FENCE_TARGET) }.is_err() {
        return false;
    }
    if unsafe { fence.GetCompletedValue() } < READBACK_FENCE_TARGET {
        let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
            return false;
        };
        if unsafe { fence.SetEventOnCompletion(READBACK_FENCE_TARGET, event) }.is_err() {
            let _ = unsafe { CloseHandle(event) };
            return false;
        }
        let wait = unsafe { WaitForSingleObject(event, READBACK_FENCE_WAIT_MS) };
        let _ = unsafe { CloseHandle(event) };
        if wait != WAIT_OBJECT_0 {
            return false;
        }
    }
    true
}

/// Record + submit a CopyTextureRegion of a tightly-packed RGBA8 buffer (`w`x`h`, must match `dst`'s
/// dims) into subresource 0 of an already-resolved game texture `dst`, on our own queue with a CPU fence
/// wait. `dst` is borrowed, never released. `false` on any COM failure or dim mismatch.
#[expect(
    dead_code,
    reason = "GPU upload path for writing a CPU-composited portrait back into a game texture. The \
              shipping composite blends into the backbuffer region with the cached COPY buffers \
              instead, so this has no caller; kept as the worked example of the UPLOAD-heap + \
              copyable-footprint + own-queue-fence sequence against a borrowed game resource."
)]
unsafe fn copy_rgba_into_resource(dst: &ID3D12Resource, w: u32, h: u32, pixels: &[u8]) -> bool {
    if pixels.len() < (w as usize) * (h as usize) * RGBA8_BPP {
        return false;
    }
    let desc: D3D12_RESOURCE_DESC = unsafe { dst.GetDesc() };
    if desc.Width as u32 != w || desc.Height != h {
        return false; // dim mismatch -- caller must match the destination texture's own size
    }
    let mut device_opt: Option<ID3D12Device> = None;
    if unsafe { dst.GetDevice(&mut device_opt) }.is_err() {
        return false;
    }
    let Some(device) = device_opt else {
        return false;
    };
    // Copyable footprint of subresource 0 (256-aligned row pitch).
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut num_rows: u32 = 0;
    let mut row_size_bytes: u64 = 0;
    let mut total_bytes: u64 = 0;
    unsafe {
        device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            Some(&mut num_rows),
            Some(&mut row_size_bytes),
            Some(&mut total_bytes),
        )
    };
    if total_bytes == 0 || footprint.Footprint.RowPitch == 0 {
        return false;
    }
    // Upload-heap buffer sized to the footprint; fill it with the RGBA rows at the 256-aligned pitch.
    let heap_props = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
    };
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: total_bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    let mut upload_opt: Option<ID3D12Resource> = None;
    if unsafe {
        device.CreateCommittedResource(
            &heap_props,
            D3D12_HEAP_FLAG_NONE,
            &buffer_desc,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &mut upload_opt,
        )
    }
    .is_err()
    {
        return false;
    }
    let Some(upload) = upload_opt else {
        return false;
    };
    let row_pitch = footprint.Footprint.RowPitch as usize;
    let src_row = (w as usize) * RGBA8_BPP;
    let mut mapped: *mut c_void = std::ptr::null_mut();
    if unsafe { upload.Map(0, None, Some(&mut mapped)) }.is_err() || mapped.is_null() {
        return false;
    }
    let dstp = mapped as *mut u8;
    for y in 0..h as usize {
        let so = y * src_row;
        let d_o = y * row_pitch;
        if so + src_row > pixels.len() || (d_o + src_row) as u64 > total_bytes {
            break;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr().add(so), dstp.add(d_o), src_row);
        }
    }
    unsafe { upload.Unmap(0, None) };
    // Record list: dst common -> COPY_DEST, CopyTextureRegion(upload -> dst sub 0), dst back to common.
    let queue_desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        Priority: 0,
        Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
        NodeMask: 0,
    };
    let Ok(queue) = (unsafe { device.CreateCommandQueue::<ID3D12CommandQueue>(&queue_desc) })
    else {
        return false;
    };
    let Ok(allocator) = (unsafe {
        device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT)
    }) else {
        return false;
    };
    let Ok(list) = (unsafe {
        device.CreateCommandList::<_, _, ID3D12GraphicsCommandList>(
            0,
            D3D12_COMMAND_LIST_TYPE_DIRECT,
            &allocator,
            None,
        )
    }) else {
        return false;
    };
    unsafe {
        record_transition(
            &list,
            dst,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )
    };
    let mut src_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(upload.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    let mut dst_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(dst.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    unsafe { list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None) };
    unsafe { ManuallyDrop::drop(&mut src_loc.pResource) };
    unsafe { ManuallyDrop::drop(&mut dst_loc.pResource) };
    unsafe {
        record_transition(
            &list,
            dst,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COMMON,
        )
    };
    if unsafe { list.Close() }.is_err() {
        return false;
    }
    let Ok(base_list) = list.cast::<ID3D12CommandList>() else {
        return false;
    };
    unsafe { queue.ExecuteCommandLists(&[Some(base_list)]) };
    let Ok(fence) = (unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }) else {
        return false;
    };
    if unsafe { queue.Signal(&fence, READBACK_FENCE_TARGET) }.is_err() {
        return false;
    }
    if unsafe { fence.GetCompletedValue() } < READBACK_FENCE_TARGET {
        let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
            return false;
        };
        if unsafe { fence.SetEventOnCompletion(READBACK_FENCE_TARGET, event) }.is_err() {
            let _ = unsafe { CloseHandle(event) };
            return false;
        }
        let wait = unsafe { WaitForSingleObject(event, READBACK_FENCE_WAIT_MS) };
        let _ = unsafe { CloseHandle(event) };
        if wait != WAIT_OBJECT_0 {
            return false;
        }
    }
    true
}

/// Create a persistent default-heap R8G8B8A8 TEXTURE2D, upload `pixels` into it via a one-shot private
/// queue, and leave it in `COPY_SOURCE` so the per-frame composite can use it as a `CopyTextureRegion`
/// source. `None` on any failure. Uncalled: the composite blends on the CPU.
#[allow(dead_code)]
unsafe fn create_portrait_source_texture(
    device: &ID3D12Device,
    pw: u32,
    ph: u32,
    pixels: &[u8],
) -> Option<ID3D12Resource> {
    let tex_heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
    };
    let tex_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: pw as u64,
        Height: ph,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    let mut tex_opt: Option<ID3D12Resource> = None;
    if unsafe {
        device.CreateCommittedResource(
            &tex_heap,
            D3D12_HEAP_FLAG_NONE,
            &tex_desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut tex_opt,
        )
    }
    .is_err()
    {
        return None;
    }
    let tex = tex_opt?;

    // Copyable footprint of subresource 0 (256-aligned row pitch).
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total_bytes: u64 = 0;
    unsafe {
        device.GetCopyableFootprints(
            &tex_desc,
            0,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut total_bytes),
        )
    };
    if total_bytes == 0 || footprint.Footprint.RowPitch == 0 {
        return None;
    }
    let buf_heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
    };
    let buf_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: total_bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    let mut upload_opt: Option<ID3D12Resource> = None;
    if unsafe {
        device.CreateCommittedResource(
            &buf_heap,
            D3D12_HEAP_FLAG_NONE,
            &buf_desc,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &mut upload_opt,
        )
    }
    .is_err()
    {
        return None;
    }
    let upload = upload_opt?;
    let row_pitch = footprint.Footprint.RowPitch as usize;
    let src_row = (pw as usize) * RGBA8_BPP;
    let mut mapped: *mut c_void = std::ptr::null_mut();
    if unsafe { upload.Map(0, None, Some(&mut mapped)) }.is_err() || mapped.is_null() {
        return None;
    }
    let dstp = mapped as *mut u8;
    for y in 0..ph as usize {
        let so = y * src_row;
        let d_o = y * row_pitch;
        if so + src_row > pixels.len() || (d_o + src_row) as u64 > total_bytes {
            break;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr().add(so), dstp.add(d_o), src_row);
        }
    }
    unsafe { upload.Unmap(0, None) };

    let queue_desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        Priority: 0,
        Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
        NodeMask: 0,
    };
    let queue = unsafe { device.CreateCommandQueue::<ID3D12CommandQueue>(&queue_desc) }.ok()?;
    let allocator = unsafe {
        device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT)
    }
    .ok()?;
    let list = unsafe {
        device.CreateCommandList::<_, _, ID3D12GraphicsCommandList>(
            0,
            D3D12_COMMAND_LIST_TYPE_DIRECT,
            &allocator,
            None,
        )
    }
    .ok()?;
    // tex was created in COPY_DEST -- copy upload -> tex sub 0, then transition tex to COPY_SOURCE.
    let mut src_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(upload.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    let mut dst_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(tex.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    unsafe { list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None) };
    unsafe { ManuallyDrop::drop(&mut src_loc.pResource) };
    unsafe { ManuallyDrop::drop(&mut dst_loc.pResource) };
    unsafe {
        record_transition(
            &list,
            &tex,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )
    };
    if unsafe { list.Close() }.is_err() {
        return None;
    }
    let base_list = list.cast::<ID3D12CommandList>().ok()?;
    unsafe { queue.ExecuteCommandLists(&[Some(base_list)]) };
    let fence = unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
    if unsafe { queue.Signal(&fence, READBACK_FENCE_TARGET) }.is_err() {
        return None;
    }
    if unsafe { fence.GetCompletedValue() } < READBACK_FENCE_TARGET {
        let event = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        let _ = unsafe { fence.SetEventOnCompletion(READBACK_FENCE_TARGET, event) };
        let wait = unsafe { WaitForSingleObject(event, READBACK_FENCE_WAIT_MS) };
        let _ = unsafe { CloseHandle(event) };
        if wait != WAIT_OBJECT_0 {
            return None;
        }
    }
    Some(tex)
}
