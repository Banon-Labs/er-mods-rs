//! The portrait frame bridge: the worker publishes the captured, alpha-keyed character
//! head here; display hosts (product Wine composite, product native overlay, standalone
//! DLL compositor) read it. Host-buildable (std + er-telemetry-core only), so host tests can
//! exercise the publish/composite path.

pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_GX_CAPTURE_HITS;
/// The kept-alive portrait `CSGxTexture` captured during ProfileSelect (0 until captured). When set,
/// the forge swaps it into its TpfResCap container's TexResCap so the loading screen shows the real
/// rendered character portrait instead of the placeholder checker.
pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_GX_KEPT;
/// The live profile-portrait offscreen render target, read back via D3D12 into CPU RGBA8 once the
/// character head has rendered (`portrait_real_pixels_enabled()` gate). Tuple = (width, height,
/// tightly-packed `width*height*4` RGBA8 pixels). `None` until a successful readback. When `Some`,
/// the now-loading forge builds its TPF from these real pixels instead of the magenta/yellow checker.
pub static LOADING_BG_PORTRAIT_RGBA: std::sync::Mutex<Option<(u32, u32, Vec<u8>)>> =
    std::sync::Mutex::new(None);
/// 1 if the read-back portrait has any non-black texel (max(R,G,B) > 24) inside a center 64x64
/// region, else 0 (a black/blank capture). Exposed as `oracle_loading_bg_portrait_gx_nonblack`.
pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_NONBLACK;
/// Bumped every time LOADING_BG_PORTRAIT_RGBA is replaced; the present overlay re-uploads its source
/// texture when it changes.
pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_RGBA_VERSION;

/// Replace the published capture and bump its version, as one step.
///
/// The present overlay re-uploads, and `portrait_onto` re-scans its alpha bounding box, only when the
/// counter moves, so every writer goes through here.
///
/// Clearing does not bump: `portrait_load_windows` reads the counter's delta as the window's publish
/// count, and the next real publish bumps anyway.
pub fn publish_portrait_rgba(width: u32, height: u32, pixels: Vec<u8>) {
    if let Ok(mut published) = LOADING_BG_PORTRAIT_RGBA.lock() {
        *published = Some((width, height, pixels));
    }
    LOADING_BG_PORTRAIT_RGBA_VERSION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// One-shot log latch for the live-display-feed (built RT content -> overlay).
pub use er_telemetry_core::counters::PROFILE_LIVE_FEED_LOGGED;

// ---------------------------------------------------------------------------------------------
// The bridge's admission predicate: has this buffer been masked at all?
//
// LOADING_BG_PORTRAIT_RGBA carries no provenance and has several writers; a color-only readback
// (`readback_offscreen_rgba8`) is alpha 255 everywhere and would draw the scene background. So
// writers and readers answer the question from the pixels, here beside the buffer. The per-window
// `PROFILE_HAVE_KEYED_FRAME` flag cannot: a switch re-arms the bake without clearing it.
//
// Binary, not a quality score: a mask-quality scorer rejected 74% of good frames. Quality belongs
// to the worker's IoU bar, its tear score and `apply_depth_alpha_key`'s degenerate rejection; this
// catches only a buffer the depth key never touched.

/// Minimum percent of transparent pixels a frame's mask must cut for the frame to count as keyed:
/// 5% is far below any real mask's share and far above a partial mask (a few cut pixels on an
/// opaque IBL box). Shared by the capture and display halves.
pub const PORTRAIT_MIN_TRANSPARENT_PCT: usize = 5;

/// Alpha at or above which a texel counts as opaque. The worker's floor test (`px[3] < 128`) and the
/// compositor must agree, or a published frame could be refused at draw time.
/// `apply_depth_alpha_key` writes 0 or 255, so anything between is a resample artifact.
pub const PORTRAIT_ALPHA_OPAQUE_MIN: u8 = 128;

/// The admission decision from an already-counted sample: `transparent_px` of `counted_px` texels
/// were below [`PORTRAIT_ALPHA_OPAQUE_MIN`]. Counts, so the compositor reuses its bounding-box pass.
/// `counted_px == 0` is an absent measurement and answers false.
pub fn portrait_mask_share_ok(transparent_px: usize, counted_px: usize) -> bool {
    if counted_px == 0 {
        return false;
    }
    transparent_px * 100 / counted_px >= PORTRAIT_MIN_TRANSPARENT_PCT
}

/// [`portrait_mask_share_ok`] over a whole RGBA8 buffer, for the publish side. A partial trailing
/// texel is not counted; an empty buffer answers false.
///
/// `apply_depth_alpha_key` fails open (fully opaque), which this rejects just like a frame the key
/// never ran on.
pub fn portrait_frame_is_masked(pixels: &[u8]) -> bool {
    // `as_chunks::<4>()` (`clippy::chunks_exact_to_as_chunks`); the remainder is a partial pixel.
    let (rgba, _remainder) = pixels.as_chunks::<4>();
    let counted = rgba.len();
    let transparent = rgba
        .iter()
        .filter(|px| px[3] < PORTRAIT_ALPHA_OPAQUE_MIN)
        .count();
    portrait_mask_share_ok(transparent, counted)
}
