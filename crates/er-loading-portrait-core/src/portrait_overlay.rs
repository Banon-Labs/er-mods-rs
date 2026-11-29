use crate::prelude::*;

// Character-portrait compositor: a pure-CPU alpha-over scale blit of the published
// LOADING_BG_PORTRAIT_RGBA onto the overlay's own backbuffer, with no game-device work (on native
// Windows the in-swapchain composite crashes the game device).

/// Overlay frames where the portrait blended onto the backbuffer (`oracle_portrait_onto_draw_hits`):
/// proof it was displayed, not just captured.
pub use er_telemetry_core::counters::PORTRAIT_ONTO_DRAW_HITS;

/// Per-window twin of [`PORTRAIT_ONTO_DRAW_HITS`], incremented at the same site so the two can never
/// disagree about what "displayed" means.
pub use er_telemetry_core::counters::PROFILE_DISPLAY_FRAMES_WINDOW;

/// Percent of the source area the crop envelope covers (`oracle_portrait_alpha_cover_pct`).
pub use er_telemetry_core::counters::PORTRAIT_ALPHA_COVER_PCT;

/// Seeding frames that moved one of the four bounds below (each a visible size step);
/// `PORTRAIT_CROP_SEED_FRAMES` counts all folds. Details go to the `portrait-crop[..]` log lines.
pub use er_telemetry_core::counters::PORTRAIT_CROP_GROWTH_EVENTS;
pub use er_telemetry_core::counters::PORTRAIT_CROP_MAXX;
pub use er_telemetry_core::counters::PORTRAIT_CROP_MAXY;
/// Crop envelope: the union of the head's alpha bounding box over the first `PORTRAIT_CROP_SEED_N`
/// frames, then frozen, so the head sways inside a fixed rect instead of the rect chasing it.
/// Render thread only.
pub use er_telemetry_core::counters::PORTRAIT_CROP_MINX;
pub use er_telemetry_core::counters::PORTRAIT_CROP_MINY;
pub use er_telemetry_core::counters::PORTRAIT_CROP_SEED_FRAMES;

/// Unmasked-frame refusals: the mask gate in `portrait_onto` and the two publish-side gates
/// (`save_swap_profile_table.rs`, `dlstring_lookat_math.rs`).
pub use er_telemetry_core::counters::PORTRAIT_BAKE_PUBLISH_REFUSED_UNMASKED;
pub use er_telemetry_core::counters::PORTRAIT_DRAW_REFUSED_UNMASKED;
const PORTRAIT_CROP_SEED_N: usize = 40;

/// True when the overlay should composite the captured character portrait: a published head exists and the
/// save picker is not owning the screen. A lock and a presence check, polled at least twice a frame
/// to decide `full_frame`.
///
/// It does not test the mask; `portrait_onto` refuses unmasked frames. The mask needs an alpha walk
/// that `portrait_onto` already makes, and this answer decides the overlay's geometry: flipping it
/// with the mask would snap the canvas from strip to full screen mid-load.
pub fn portrait_overlay_active() -> bool {
    if save_picker_overlay_active() {
        return false;
    }
    LOADING_BG_PORTRAIT_RGBA
        .lock()
        .ok()
        .map(|g| {
            g.as_ref()
                .is_some_and(|(sw, sh, px)| *sw > 0 && *sh > 0 && !px.is_empty())
        })
        .unwrap_or(false)
}

/// The alpha bounding box and transparency census of one published capture, scanned once per
/// capture. Keyed by [`LOADING_BG_PORTRAIT_RGBA_VERSION`] and the dims.
#[derive(Clone, Copy)]
struct PortraitAlphaScan {
    version: usize,
    sw: usize,
    sh: usize,
    minx: usize,
    miny: usize,
    maxx: usize,
    maxy: usize,
    any: bool,
    counted: usize,
    transparent: usize,
}

static PORTRAIT_ALPHA_SCAN: std::sync::Mutex<Option<PortraitAlphaScan>> =
    std::sync::Mutex::new(None);

/// Composite the captured character portrait onto the overlay's full-frame RGBA buffer (`w`x`h`). Reads the
/// alpha-keyed head from LOADING_BG_PORTRAIT_RGBA and nearest-neighbor scale-blits it (alpha-over)
/// into the cover rect. Returns false when nothing is published or the frame is unmasked. Pure CPU.
pub fn portrait_onto(buf: &mut [u8], w: usize, h: usize) -> bool {
    if w == 0 || h == 0 {
        return false;
    }
    // Borrowed, never cloned: cloning cost 3.23s of the DLL's 3.60s on the main thread in one run.
    // The guard only delays the portrait worker.
    let Ok(guard) = LOADING_BG_PORTRAIT_RGBA.lock() else {
        return false;
    };
    let Some((sw, sh, spx)) = guard.as_ref() else {
        return false;
    };
    let (sw, sh) = (*sw as usize, *sh as usize);
    if sw == 0 || sh == 0 || spx.len() < sw * sh * 4 {
        return false;
    }
    // Strided scan (1 in 9, alpha > 8) for the head's bounding box, which also counts transparent
    // texels for the mask gate: a 5%-vs-100% question a uniform sample answers well.
    const ATHRESH: u8 = 8;
    const STRIDE: usize = 3;
    // The buffer is replaced whole and the version bumped each time, so scan once per version.
    let version = LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst);
    let cached = PORTRAIT_ALPHA_SCAN
        .lock()
        .ok()
        .and_then(|g| *g)
        .filter(|scan| scan.version == version && scan.sw == sw && scan.sh == sh);
    let scan = match cached {
        Some(scan) => scan,
        None => {
            let (mut minx, mut miny, mut maxx, mut maxy) = (sw, sh, 0usize, 0usize);
            let mut any = false;
            let (mut counted, mut transparent) = (0usize, 0usize);
            let mut y = 0;
            while y < sh {
                let row = y * sw;
                let mut x = 0;
                while x < sw {
                    let a = spx[(row + x) * 4 + 3];
                    counted += 1;
                    if a < PORTRAIT_ALPHA_OPAQUE_MIN {
                        transparent += 1;
                    }
                    if a > ATHRESH {
                        any = true;
                        if x < minx {
                            minx = x;
                        }
                        if x > maxx {
                            maxx = x;
                        }
                        if y < miny {
                            miny = y;
                        }
                        if y > maxy {
                            maxy = y;
                        }
                    }
                    x += STRIDE;
                }
                y += STRIDE;
            }
            let scan = PortraitAlphaScan {
                version,
                sw,
                sh,
                minx,
                miny,
                maxx,
                maxy,
                any,
                counted,
                transparent,
            };
            if let Ok(mut g) = PORTRAIT_ALPHA_SCAN.lock() {
                *g = Some(scan);
            }
            scan
        }
    };
    let PortraitAlphaScan {
        minx,
        miny,
        maxx,
        maxy,
        any,
        counted,
        transparent,
        ..
    } = scan;
    if !any || maxx < minx || maxy < miny {
        return false;
    }
    // Mask gate, before the crop fold and the blit. An unmasked frame is alpha 255 everywhere: the
    // blit would draw its scene background, and its full-square bounding box would pin the frozen
    // crop envelope at maximum for the rest of the screen. Until a masked frame exists, no head is
    // drawn; the rest of the canvas is unaffected. See `portrait_mask_share_ok` for the predicate.
    if !portrait_mask_share_ok(transparent, counted) {
        PORTRAIT_DRAW_REFUSED_UNMASKED.fetch_add(1, Ordering::SeqCst);
        return false;
    }
    // Fold this frame into the envelope during the seed window. The counter saturates, so
    // `== PORTRAIT_CROP_SEED_N` means frozen.
    let seeded = PORTRAIT_CROP_SEED_FRAMES
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            (n < PORTRAIT_CROP_SEED_N).then_some(n + 1)
        })
        .unwrap_or_else(|frozen| frozen);
    // `fetch_min`/`fetch_max` return the prior bounds, so growth detection costs four comparisons.
    let grew = (seeded < PORTRAIT_CROP_SEED_N).then(|| {
        (
            PORTRAIT_CROP_MINX.fetch_min(minx, Ordering::SeqCst),
            PORTRAIT_CROP_MINY.fetch_min(miny, Ordering::SeqCst),
            PORTRAIT_CROP_MAXX.fetch_max(maxx, Ordering::SeqCst),
            PORTRAIT_CROP_MAXY.fetch_max(maxy, Ordering::SeqCst),
        )
    });
    let grew = grew.filter(|&(pminx, pminy, pmaxx, pmaxy)| {
        minx < pminx || miny < pminy || maxx > pmaxx || maxy > pmaxy
    });
    let cminx = PORTRAIT_CROP_MINX.load(Ordering::SeqCst).min(sw - 1);
    let cminy = PORTRAIT_CROP_MINY.load(Ordering::SeqCst).min(sh - 1);
    let cmaxx = PORTRAIT_CROP_MAXX
        .load(Ordering::SeqCst)
        .min(sw - 1)
        .max(cminx);
    let cmaxy = PORTRAIT_CROP_MAXY
        .load(Ordering::SeqCst)
        .min(sh - 1)
        .max(cminy);
    let crop_w = (cmaxx - cminx + 1).max(1);
    let crop_h = (cmaxy - cminy + 1).max(1);
    let cover_pct = crop_w * crop_h * 100 / (sw * sh);
    PORTRAIT_ALPHA_COVER_PCT.store(cover_pct, Ordering::SeqCst);
    // The whole render covers the screen; the bar is drawn after this (boot_view_rasterize).
    let (src_x, src_y, src_w, src_h) = (0usize, 0usize, sw, sh);
    let (dst_w, dst_h, x0, y0) = portrait_cover_rect(w, h, src_w, src_h);
    // Log each envelope growth: the seed window is under a second, too short for an external
    // sampler, and each growth is a visible size step. A steady envelope logs nothing.
    if let Some((pminx, pminy, pmaxx, pmaxy)) = grew {
        let events = PORTRAIT_CROP_GROWTH_EVENTS.fetch_add(1, Ordering::SeqCst) + 1;
        let scale = dst_h as f64 / crop_h as f64;
        if seeded == 0 {
            // First fold: the previous bounds are reset sentinels, so print the starting rect.
            append_autoload_debug(format_args!(
                "portrait-crop[s{seeded}/{PORTRAIT_CROP_SEED_N}]: seed#{events} box=({cminx},{cminy})-({cmaxx},{cmaxy}) crop={crop_w}x{crop_h} crop_h={crop_h} cover={cover_pct}% dst={dst_w}x{dst_h} scale={scale:.4} src={sw}x{sh}"
            ));
        } else {
            // Signed deltas: a min bound falling or a max bound rising is growth (dminy < 0 = the
            // top of the head rose). `maxy` saturates at the bottom row on the first frame.
            let prev_h = (pmaxy + 1).saturating_sub(pminy).max(1);
            let d = |prev: usize, now: usize| now as isize - prev as isize;
            let named = |moved: bool, name: &'static str| if moved { name } else { "" };
            append_autoload_debug(format_args!(
                "portrait-crop[s{seeded}/{PORTRAIT_CROP_SEED_N}]: grow#{events} box=({cminx},{cminy})-({cmaxx},{cmaxy}) crop={crop_w}x{crop_h} crop_h {prev_h}->{crop_h} ({:+}) head=x{:.3} moved=[{}{}{}{}] dminx={:+} dminy={:+} dmaxx={:+} dmaxy={:+} cover={cover_pct}% scale={scale:.4} src={sw}x{sh}",
                d(prev_h, crop_h),
                prev_h as f64 / crop_h as f64,
                named(minx < pminx, "minx "),
                named(miny < pminy, "miny "),
                named(maxx > pmaxx, "maxx "),
                named(maxy > pmaxy, "maxy "),
                d(pminx, cminx),
                d(pminy, cminy),
                d(pmaxx, cmaxx),
                d(pmaxy, cmaxy),
            ));
        }
    }
    // Once per window, on the frame that freezes the envelope.
    if seeded + 1 == PORTRAIT_CROP_SEED_N {
        append_autoload_debug(format_args!(
            "portrait-crop[s{}/{PORTRAIT_CROP_SEED_N}]: FROZEN box=({cminx},{cminy})-({cmaxx},{cmaxy}) crop={crop_w}x{crop_h} crop_h={crop_h} growths={} cover={cover_pct}% dst={dst_w}x{dst_h} scale={:.4} src={sw}x{sh} -- envelope final for this window; apparent head size is dst_h/crop_h from here on",
            seeded + 1,
            PORTRAIT_CROP_GROWTH_EVENTS.load(Ordering::SeqCst),
            dst_h as f64 / crop_h as f64,
        ));
    }
    for dy in 0..dst_h {
        let Some(ty) = y0.checked_add_unsigned(dy).filter(|ty| *ty >= 0) else {
            continue;
        };
        let ty = ty as usize;
        if ty >= h {
            break;
        }
        let sy = (src_y + dy * src_h / dst_h).min(sh - 1);
        for dx in 0..dst_w {
            let Some(tx) = x0.checked_add_unsigned(dx).filter(|tx| *tx >= 0) else {
                continue;
            };
            let tx = tx as usize;
            if tx >= w {
                break;
            }
            let sx = (src_x + dx * src_w / dst_w).min(sw - 1);
            let si = (sy * sw + sx) * 4;
            let a = spx[si + 3] as u32;
            if a == 0 {
                continue; // keyed-out background: let the overlay/black show through
            }
            let di = (ty * w + tx) * 4;
            let ia = 255 - a;
            buf[di] = ((spx[si] as u32 * a + buf[di] as u32 * ia) / 255) as u8;
            buf[di + 1] = ((spx[si + 1] as u32 * a + buf[di + 1] as u32 * ia) / 255) as u8;
            buf[di + 2] = ((spx[si + 2] as u32 * a + buf[di + 2] as u32 * ia) / 255) as u8;
            buf[di + 3] = 255;
        }
    }
    PORTRAIT_ONTO_DRAW_HITS.fetch_add(1, Ordering::SeqCst);
    PROFILE_DISPLAY_FRAMES_WINDOW.fetch_add(1, Ordering::SeqCst);
    true
}

/// Destination rect for the render, scaled to cover the viewport and centred: `(w, h, x0, y0)`.
///
/// The render has the display's shape (`profile_offscreen_size_target`), so this is usually an exact
/// fit at the origin. It scales the whole render, not the head's bounding box, so the scale depends
/// on the display alone and every character is framed the same (the box grows with the silhouette).
/// When the aspects disagree (the game moved monitors after the size row was patched) it covers and
/// crops rather than letterboxing, which is why the origin is signed.
#[must_use]
pub fn portrait_cover_rect(
    screen_w: usize,
    screen_h: usize,
    src_w: usize,
    src_h: usize,
) -> (usize, usize, isize, isize) {
    if src_w == 0 || src_h == 0 {
        return (screen_w, screen_h, 0, 0);
    }
    // The larger scale factor wins, compared by cross-multiplication to stay in integers.
    let (dst_w, dst_h) = if src_w * screen_h >= src_h * screen_w {
        ((screen_h * src_w / src_h).max(1), screen_h)
    } else {
        (screen_w, (screen_w * src_h / src_w).max(1))
    };
    let x0 = (screen_w as isize - dst_w as isize) / 2;
    let y0 = (screen_h as isize - dst_h as isize) / 2;
    (dst_w, dst_h, x0, y0)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_render_shaped_like_the_screen_fills_it_exactly() {
        for (w, h) in [(3840usize, 2160usize), (2560, 1440), (1920, 1080)] {
            let (dst_w, dst_h, x0, y0) = super::portrait_cover_rect(w, h, w, h);
            assert_eq!((dst_w, dst_h, x0, y0), (w, h, 0, 0), "{w}x{h}");
        }
    }

    #[test]
    fn a_mismatched_render_covers_and_centres_rather_than_letterboxing() {
        // A square render on a 16:9 screen covers the width and overflows top and bottom evenly.
        let (dst_w, dst_h, x0, y0) = super::portrait_cover_rect(3840, 2160, 1542, 1542);
        assert_eq!(dst_w, 3840, "the wide axis is filled exactly");
        assert_eq!(
            dst_h, 3840,
            "the square keeps its shape, so the height overflows"
        );
        assert_eq!(x0, 0);
        assert_eq!(
            y0,
            (2160 - 3840) / 2,
            "the overflow is split between top and bottom"
        );
        assert!(y0 < 0);
    }

    #[test]
    fn a_square_render_on_a_square_screen_is_untouched() {
        assert_eq!(
            super::portrait_cover_rect(1000, 1000, 1542, 1542),
            (1000, 1000, 0, 0)
        );
    }

    #[test]
    fn a_zero_sized_render_yields_the_viewport_rather_than_dividing_by_it() {
        assert_eq!(
            super::portrait_cover_rect(1920, 1080, 0, 0),
            (1920, 1080, 0, 0)
        );
    }
    use super::*;

    /// Serializes the tests that drive `portrait_onto`: they share the global frame bridge and crop
    /// envelope. Poison is recovered so one failing test does not fail the others.
    static PORTRAIT_GLOBALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The envelope part of the per-window reset (`loading_portrait_drop_published_bridge` is
    /// Windows-only).
    fn reset_crop_envelope() {
        PORTRAIT_CROP_MINX.store(usize::MAX, Ordering::SeqCst);
        PORTRAIT_CROP_MINY.store(usize::MAX, Ordering::SeqCst);
        PORTRAIT_CROP_MAXX.store(0, Ordering::SeqCst);
        PORTRAIT_CROP_MAXY.store(0, Ordering::SeqCst);
        PORTRAIT_CROP_SEED_FRAMES.store(0, Ordering::SeqCst);
        PORTRAIT_CROP_GROWTH_EVENTS.store(0, Ordering::SeqCst);
    }

    /// Build an 8x8 red RGBA8 source. `keyed` gives it a transparent 1px border (28 of 64 texels
    /// cut, ~44%); otherwise every texel is opaque, as a color-only readback produces.
    fn red_source(keyed: bool) -> (u32, u32, Vec<u8>) {
        let (sw, sh) = (8usize, 8usize);
        let mut px = vec![0u8; sw * sh * 4];
        for (i, texel) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % sw, i / sw);
            let edge = x == 0 || y == 0 || x == sw - 1 || y == sh - 1;
            texel[0] = 255;
            texel[3] = if keyed && edge { 0 } else { 255 };
        }
        (sw as u32, sh as u32, px)
    }

    /// The same 8x8 head with a taller opaque region: only column x=0 is cut, so the strided scan
    /// (`STRIDE = 3`, samples at 0/3/6) sees an opaque texel at y=0 and reports `miny = 0` instead of 3:
    /// the top of the head rising.
    fn tall_source() -> (u32, u32, Vec<u8>) {
        let (sw, sh) = (8usize, 8usize);
        let mut px = vec![0u8; sw * sh * 4];
        for (i, texel) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            texel[0] = 255;
            texel[3] = if i % sw == 0 { 0 } else { 255 };
        }
        (sw as u32, sh as u32, px)
    }

    /// Capture sink for the crop diagnostics. Only `portrait-crop` lines are kept, so a concurrently
    /// running test that logs something else through the shared host cannot pollute the assertions.
    static CROP_LOG: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    fn capture_crop_log(args: std::fmt::Arguments<'_>) {
        let line = std::fmt::format(args);
        if line.starts_with("portrait-crop") {
            CROP_LOG
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(line);
        }
    }

    /// Install the capturing logger (idempotent) and drain the buffer.
    fn take_crop_log() -> Vec<String> {
        install_host(PortraitHost {
            append_autoload_debug: capture_crop_log,
            ..PortraitHost::defaults()
        });
        std::mem::take(&mut *CROP_LOG.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The mask gate, both verdicts. The unmasked half also asserts the buffer and the crop seed
    /// counter were untouched: both damage paths.
    #[test]
    fn portrait_onto_refuses_unmasked_frame_and_draws_keyed_one() {
        let _serial = PORTRAIT_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h) = (16usize, 12usize);

        // UNMASKED: a fully opaque capture must not draw and must not seed the envelope.
        let (sw, sh, spx) = red_source(false);
        publish_portrait_rgba(sw, sh, spx);
        let refused_before = PORTRAIT_DRAW_REFUSED_UNMASKED.load(Ordering::SeqCst);
        let seeded_before = PORTRAIT_CROP_SEED_FRAMES.load(Ordering::SeqCst);
        let hits_before = PORTRAIT_ONTO_DRAW_HITS.load(Ordering::SeqCst);
        let mut buf = vec![0u8; w * h * 4];
        assert!(
            !portrait_onto(&mut buf, w, h),
            "an unmasked (fully opaque) capture must not be composited"
        );
        assert!(
            buf.iter().all(|&b| b == 0),
            "a refused frame must leave the destination untouched"
        );
        assert_eq!(
            PORTRAIT_CROP_SEED_FRAMES.load(Ordering::SeqCst),
            seeded_before,
            "a refused frame must not seed the frozen crop envelope"
        );
        assert_eq!(
            PORTRAIT_ONTO_DRAW_HITS.load(Ordering::SeqCst),
            hits_before,
            "a refused frame is not a draw hit"
        );
        assert_eq!(
            PORTRAIT_DRAW_REFUSED_UNMASKED.load(Ordering::SeqCst),
            refused_before + 1,
            "the refusal must be counted, or a run cannot prove the gate engaged"
        );

        // KEYED: the same head with a real alpha cut composites normally.
        let (sw, sh, spx) = red_source(true);
        publish_portrait_rgba(sw, sh, spx);
        assert!(
            portrait_onto(&mut buf, w, h),
            "a depth-keyed capture must still be composited"
        );
        let red = buf
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 200 && px[1] < 30 && px[2] < 30 && px[3] == 255)
            .count();
        assert!(
            red > 0,
            "expected the keyed head to blend, got {red} red px"
        );
        assert_eq!(
            PORTRAIT_DRAW_REFUSED_UNMASKED.load(Ordering::SeqCst),
            refused_before + 1,
            "a keyed frame must not be counted as a refusal"
        );

        if let Ok(mut g) = LOADING_BG_PORTRAIT_RGBA.lock() {
            *g = None;
        }
    }

    /// Feeding one unchanging source past the seed window: the seed counter saturates, and only the
    /// frame that established the envelope counts as growth.
    #[test]
    fn crop_seed_counter_saturates_and_growth_counts_only_real_moves() {
        let _serial = PORTRAIT_GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h) = (16usize, 12usize);
        reset_crop_envelope();
        let (sw, sh, spx) = red_source(true);
        publish_portrait_rgba(sw, sh, spx);
        let mut buf = vec![0u8; w * h * 4];
        let _ = take_crop_log();
        let frames = PORTRAIT_CROP_SEED_N + 5;
        for _ in 0..frames {
            assert!(portrait_onto(&mut buf, w, h), "keyed source must composite");
        }
        assert_eq!(
            PORTRAIT_CROP_SEED_FRAMES.load(Ordering::SeqCst),
            PORTRAIT_CROP_SEED_N,
            "the seed counter must saturate at the seed window, not keep counting composited frames"
        );
        assert_eq!(
            PORTRAIT_CROP_GROWTH_EVENTS.load(Ordering::SeqCst),
            1,
            "an unchanging source moves the envelope exactly once, on the frame that establishes it"
        );
        // 45 frames log exactly two lines: the seed and the freeze.
        let log = take_crop_log();
        assert_eq!(
            log.len(),
            2,
            "a steady envelope must log only its seed and its freeze, got {log:#?}"
        );
        assert!(
            log[0].starts_with("portrait-crop[s0/40]: seed#1 box=(3,3)-(6,6) crop=4x4 crop_h=4 "),
            "unexpected seed line: {}",
            log[0]
        );
        assert!(
            log[1].contains("FROZEN box=(3,3)-(6,6) crop=4x4 crop_h=4 growths=1"),
            "unexpected freeze line: {}",
            log[1]
        );

        // A real growth in a fresh window: the taller source raises the top of the head.
        reset_crop_envelope();
        let _ = take_crop_log();
        assert!(portrait_onto(&mut buf, w, h), "keyed source must composite");
        let (sw, sh, spx) = tall_source();
        publish_portrait_rgba(sw, sh, spx);
        assert!(
            portrait_onto(&mut buf, w, h),
            "taller source must composite"
        );
        let log = take_crop_log();
        assert_eq!(
            log.len(),
            2,
            "expected a seed line and one growth line, got {log:#?}"
        );
        for expected in [
            "portrait-crop[s1/40]: grow#2 ",
            "box=(3,0)-(6,6) crop=4x7 ",
            "crop_h 4->7 (+3) ",
            "moved=[miny ] ",
            "dminx=+0 dminy=-3 dmaxx=+0 dmaxy=+0 ",
        ] {
            assert!(
                log[1].contains(expected),
                "growth line missing {expected:?}: {}",
                log[1]
            );
        }
        assert_eq!(
            PORTRAIT_CROP_GROWTH_EVENTS.load(Ordering::SeqCst),
            2,
            "the growth counter must count the move the log line describes"
        );

        reset_crop_envelope();
        if let Ok(mut g) = LOADING_BG_PORTRAIT_RGBA.lock() {
            *g = None;
        }
    }

    /// The bridge's admission rule on its own, including the degenerate inputs a caller can reach:
    /// an empty buffer is an absent measurement, not a masked frame, and must not admit anything.
    #[test]
    fn mask_predicate_is_binary_and_fails_closed() {
        assert!(!portrait_frame_is_masked(&red_source(false).2));
        assert!(portrait_frame_is_masked(&red_source(true).2));
        assert!(!portrait_frame_is_masked(&[]));
        assert!(!portrait_mask_share_ok(0, 0));
        // Exactly at the floor passes; one short of it does not.
        assert!(portrait_mask_share_ok(PORTRAIT_MIN_TRANSPARENT_PCT, 100));
        assert!(!portrait_mask_share_ok(
            PORTRAIT_MIN_TRANSPARENT_PCT - 1,
            100
        ));
    }
}
