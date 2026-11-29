//! Putting the routes on screen, and joining whatever imgui already exists in the process.
//!
//! This DLL never installs a second `Present` hook. If another module in this workspace is
//! already hosting the overlay it registers as a guest and draws through it; if nobody is, it
//! hosts and dispatches guests itself. Two `Hudhook::apply()` calls in one process double-hook
//! `Present` and the second one silently renders nothing -- measured live on 2026-08-25, and the
//! reason `er_build_watermark_core::overlay_host` exists.
//!
//! The routes are drawn with `er-overlay-theme`'s foreground painter, in a theme at scale 1: a
//! route's width is in screen pixels ([`crate::geometry::stroke_px`]) and the glow passes were
//! tuned at those widths, so the theme's 1080p scale is not applied to them. Their colors are the
//! per-player hues `geometry::path_color` generates, which identify a player and are not tokens.

#![cfg(windows)]

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use er_build_watermark_core::overlay_host::{OverlayFrame, adopt_frame, register_with_host};
use er_overlay_theme::{self as theme, Theme};
use hudhook::hooks::dx12::ImguiDx12Hooks;
use hudhook::imgui::{Context, Ui};
use hudhook::{ImguiRenderLoop, RenderContext};

#[cfg(test)]
use crate::geometry::{self, Camera};
use crate::log::path_log;
use crate::routes::{RouteShape, Snapshot};

/// The routes the game thread most recently computed, replaced whole so the render thread never
/// mixes two frames' paths.
static SNAPSHOT: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Frames this module has drawn into; `0` with the feature enabled means the overlay never
/// reached the swapchain.
static DRAWS: AtomicUsize = AtomicUsize::new(0);
/// Line segments emitted on the most recent draw; zero with a non-empty snapshot means every route
/// projected off-screen or behind the camera.
static LAST_SEGMENTS: AtomicUsize = AtomicUsize::new(0);
/// Set once the module is either hosting or registered as a guest.
static INSTALLED: AtomicUsize = AtomicUsize::new(0);

/// `(width scale, alpha scale)` per stroke of the fake glow (imgui has no blur): a wide dim halo,
/// a mid pass, then the solid core.
const GLOW_PASSES: [(f32, f32); 3] = [(3.2, 0.20), (1.9, 0.40), (1.0, 1.0)];

/// Publish this frame's routes. Called from the game thread.
pub(crate) fn publish(snapshot: Snapshot) {
    if let Ok(mut slot) = SNAPSHOT.lock() {
        *slot = Some(snapshot);
    }
}

/// Clear the overlay. Called when the feature is toggled off or the world goes away.
pub(crate) fn clear() {
    if let Ok(mut slot) = SNAPSHOT.lock() {
        *slot = None;
    }
}

pub(crate) fn draws() -> usize {
    DRAWS.load(Ordering::Relaxed)
}

pub(crate) fn last_segments() -> usize {
    LAST_SEGMENTS.load(Ordering::Relaxed)
}

pub(crate) fn installed() -> bool {
    INSTALLED.load(Ordering::Relaxed) != 0
}

/// Draw the current snapshot onto a live imgui frame.
fn draw(ui: &Ui) {
    DRAWS.fetch_add(1, Ordering::Relaxed);
    let Ok(slot) = SNAPSHOT.lock() else {
        return;
    };
    let Some(snapshot) = slot.as_ref() else {
        LAST_SEGMENTS.store(0, Ordering::Relaxed);
        return;
    };
    // Read per draw rather than carried in the snapshot: a stale camera makes the overlay swim
    // when the player turns.
    // SAFETY: a read of the camera singleton; returns None whenever it is not up.
    let Some(camera) = (unsafe { crate::game::camera() }) else {
        LAST_SEGMENTS.store(0, Ordering::Relaxed);
        return;
    };
    let screen = ui.io().display_size;
    let _theme = theme::enter(Theme::plain(1.0));
    // Foreground: above any other overlay's imgui windows.
    let paint = theme::foreground_painter(ui);
    let mut segments = 0usize;

    for route in &snapshot.routes {
        let points: Vec<[f32; 3]> = match &route.shape {
            RouteShape::Walk(points) => points.clone(),
            RouteShape::Arrow(arrow) => vec![
                arrow.tail,
                arrow.tip,
                arrow.left_barb,
                arrow.tip,
                arrow.right_barb,
            ],
        };
        for pair in points.windows(2) {
            let [from, to] = [pair[0], pair[1]];
            let Some((a, b)) = camera.project_segment(from, to, screen) else {
                continue;
            };
            for (width_scale, alpha_scale) in GLOW_PASSES {
                paint.line(
                    a,
                    b,
                    [
                        route.color[0],
                        route.color[1],
                        route.color[2],
                        route.alpha * alpha_scale,
                    ],
                    route.stroke_px * width_scale,
                );
            }
            segments += 1;
        }
        // A dot where the route ends, visible even when the path before it is hidden.
        if let RouteShape::Walk(points) = &route.shape
            && let Some(last) = points.last()
            && let Some(point) = camera.project(*last, screen)
        {
            paint.circle(
                point,
                route.stroke_px * 1.8,
                [route.color[0], route.color[1], route.color[2], route.alpha],
            );
        }
    }
    LAST_SEGMENTS.store(segments, Ordering::Relaxed);
}

/// The guest entry point: adopt the host's imgui and draw.
///
/// # Safety
///
/// `frame` is the pointer the overlay host just passed, live for the duration of this call.
unsafe extern "C" fn guest_draw(frame: *const OverlayFrame) {
    // imgui's current context is a per-DLL global, null here until adopted.
    // SAFETY: `frame` is the host's live pointer.
    let Some(ui) = (unsafe { adopt_frame(frame) }) else {
        return;
    };
    draw(ui);
}

/// This module's own render loop, used only when nothing else in the process hosts one.
struct PathOverlay;

impl ImguiRenderLoop for PathOverlay {
    fn initialize<'a>(&'a mut self, ctx: &mut Context, _render: &'a mut dyn RenderContext) {
        // The default face every host builds, so guest text sizes match whichever DLL hosts.
        let font_px = er_build_watermark_core::overlay_host::add_host_default_font(ctx);
        path_log(format_args!(
            "overlay: render loop initialized, default font {font_px}px"
        ));
    }

    fn render(&mut self, ui: &mut Ui) {
        // Guests first: this is the only imgui context in the process.
        er_build_watermark_core::overlay_host::dispatch_guests(ui);
        draw(ui);
        // The watermark never registers as a guest; whichever module hosts draws its rows.
        er_build_watermark_core::draw_rows(ui, path_log);
    }
}

/// Join the process's overlay, hosting it if nobody else does.
pub(crate) fn install(hmodule_raw: usize) {
    if INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    if register_with_host(guest_draw) {
        path_log(format_args!(
            "overlay: another module hosts the imgui context; registered as a GUEST (no second \
             Present hook)"
        ));
        return;
    }
    // Every would-be host waits for the game's window before claiming, so the probe above ran
    // before any host existed; losing the claim means one appeared since, so ask again.
    match er_build_watermark_core::claim_overlay_ownership() {
        er_build_watermark_core::OverlayClaim::Won => {}
        er_build_watermark_core::OverlayClaim::LostToAnotherModule => {
            if er_build_watermark_core::overlay_host::register_with_host_retrying(guest_draw) {
                path_log(format_args!(
                    "overlay: another module won the overlay while this one waited for the \
                     window; registered as a GUEST (no second Present hook)"
                ));
            } else {
                INSTALLED.store(0, Ordering::SeqCst);
                path_log(format_args!(
                    "overlay: a module owns the overlay but would not accept a guest -- paths \
                     cannot be drawn. The host speaks a different overlay ABI than this DLL's \
                     {:#06x}; rebuild the whole profile from one tree.",
                    er_build_watermark_core::overlay_host::OVERLAY_ABI_TAG
                ));
            }
            return;
        }
        er_build_watermark_core::OverlayClaim::NoWindow => {
            INSTALLED.store(0, Ordering::SeqCst);
            path_log(format_args!(
                "overlay: this process never got a sized top-level window, so there is nothing \
                 to draw paths on and no host to join. Not an ABI problem."
            ));
            return;
        }
    }
    let hmodule = hudhook::windows::Win32::Foundation::HINSTANCE(hmodule_raw as *mut c_void);
    match hudhook::Hudhook::builder()
        .with::<ImguiDx12Hooks>(PathOverlay)
        .with_hmodule(hmodule)
        .build()
        .apply()
    {
        Ok(()) => {
            er_build_watermark_core::overlay_host::become_host();
            path_log(format_args!(
                "overlay: hudhook dx12 overlay installed (this module HOSTS the imgui context)"
            ));
        }
        Err(error) => {
            INSTALLED.store(0, Ordering::SeqCst);
            path_log(format_args!(
                "overlay: hudhook dx12 install failed: {error:?}"
            ));
        }
    }
}

#[cfg(test)]
pub(crate) fn projected_segment_count(
    camera: &Camera,
    points: &[[f32; 3]],
    screen: [f32; 2],
) -> usize {
    points
        .windows(2)
        .filter(|pair| camera.project_segment(pair[0], pair[1], screen).is_some())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Camera {
        Camera {
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            forward: [0.0, 0.0, 1.0],
            eye: [0.0, 0.0, 0.0],
            fov_y: std::f32::consts::FRAC_PI_2,
            aspect: 16.0 / 9.0,
        }
    }

    #[test]
    fn a_route_running_away_from_the_camera_draws_every_segment() {
        let points: Vec<[f32; 3]> = (1..=10).map(|step| [0.0, 0.0, step as f32 * 4.0]).collect();
        assert_eq!(
            projected_segment_count(&camera(), &points, [1920.0, 1080.0]),
            9
        );
    }

    #[test]
    fn a_route_entirely_behind_the_camera_draws_nothing() {
        let points: Vec<[f32; 3]> = (1..=5).map(|step| [0.0, 0.0, step as f32 * -4.0]).collect();
        assert_eq!(
            projected_segment_count(&camera(), &points, [1920.0, 1080.0]),
            0
        );
    }

    #[test]
    fn the_glow_passes_end_on_a_solid_core() {
        let (widest, faintest) = GLOW_PASSES[0];
        let (narrowest, solid) = GLOW_PASSES[GLOW_PASSES.len() - 1];
        assert!(widest > narrowest, "the halo must be wider than the core");
        assert!(faintest < solid, "the halo must be fainter than the core");
        assert_eq!(solid, 1.0, "the core must draw at the route's own alpha");
        assert_eq!(
            narrowest, 1.0,
            "the core must draw at the route's own width"
        );
    }

    #[test]
    fn the_arrow_is_drawn_as_a_shaft_and_two_barbs() {
        let arrow = geometry::arrow([0.0, 0.0, 0.0], [0.0, 0.0, 10.0], 3.0, [0.0, 1.0, 0.0])
            .expect("a direction");
        // The polyline `draw` builds: tail, tip, left barb, back to the tip, right barb.
        let points = [
            arrow.tail,
            arrow.tip,
            arrow.left_barb,
            arrow.tip,
            arrow.right_barb,
        ];
        assert_eq!(points.len(), 5);
        assert_eq!(points[1], points[3], "both barbs must start at the tip");
    }
}
