use crate::prelude::*;

// Loading-screen character-stats block on the native-Windows isolated overlay.
//
// The game-menu-font stats (MenuFont_01 via `er_gfx::raster::RasterFont`, from the game's
// `font.gfx`) on the separate-window overlay, at 5% width / 60% height.
//
// The composite is pure CPU (`render_lines_to_rgba` -> versioned screen bitmap ->
// `blend_rgba_over`) and never touches the game's D3D12 device, whose shared use crashes the
// native AMD driver. The lines come from `maybe_build_stats_text` on the game thread; this path
// only re-rasters them at screen scale.

/// Cumulative count of overlay frames where the stats block actually blended onto the backbuffer
/// (`oracle_overlay_stats_draw_hits`): the composite ran, not that the pixels look right.
pub use er_telemetry_core::counters::OVERLAY_STATS_DRAW_HITS;

/// True when the overlay should composite the loading-screen stats block: whenever a stats bitmap exists
/// (the game thread has built readable lines), except while the save picker owns the screen. No
/// raster, so cheap enough to poll every frame.
pub fn stats_overlay_active() -> bool {
    !save_picker_overlay_active() && crate::stats_text_available()
}

/// Composite the loading-screen stats block onto the overlay's full-frame RGBA buffer (`w`x`h`, RGBA8).
/// Re-rasters the lines at screen scale and alpha-blends them at (5% width, 60% height). False when
/// no bitmap exists yet. Pure CPU.
pub fn overlay_stats_onto(buf: &mut [u8], w: usize, h: usize) -> bool {
    if w == 0 || h == 0 {
        return false;
    }
    // Sized from the screen height (h * 48/2056: ~50px at 2160p, ~25px at 1080p), not w.max(h),
    // which gave ~90px at 4K and collided with the bar.
    let Some((sw, sh, rgba, _ver)) = crate::stats_text_screen_bitmap(h as u32) else {
        return false;
    };
    if sw == 0 || sh == 0 || rgba.is_empty() {
        return false;
    }
    // Text top-left at (5% width, 60% height), a direct screen coordinate (no crop).
    let x0 = (w * 5 / 100) as i32;
    let y0 = (h * 60 / 100) as i32;
    crate::blend_rgba_over(
        buf,
        w as u32,
        h as u32,
        crate::Rgba8Src {
            px: &rgba,
            w: sw,
            h: sh,
        },
        x0,
        y0,
    );
    OVERLAY_STATS_DRAW_HITS.fetch_add(1, Ordering::SeqCst);
    true
}
