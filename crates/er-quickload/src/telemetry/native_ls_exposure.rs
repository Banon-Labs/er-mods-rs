#[allow(unused_imports)]
use super::*;

// Native loading-screen exposure, measured per frame at Present: when the game's
// `CS::LoadingScreen` is live and the cover did not draw, the frame is latched as an exposure frame
// and attributed to the gate that blocked the cover. Telemetry only; nothing here changes what is
// drawn. (`oracle_boot_view_native_exposure_*` is different: it counts cover resumes in the cover
// state machine.)
//
// The cover owns boot and System->Quit -> Load Character loads only; fast travel, death respawn and
// area-transition screens are filed under `NATIVE_LS_GATE_UNOWNED_LOAD` (discriminator:
// `er_telemetry_core::counters::cover_owns_current_loading_screen`).
//
// Reading the oracles:
//   oracle_native_ls_exposure_owned_frames  > 0  the DEFECT: a screen the cover owed the user and
//                                      did not draw. This is the acceptance number.
//   oracle_native_ls_exposure_frames   every uncovered vanilla-loading-screen frame, owned or not
//   oracle_native_ls_exposure_max_run  == 1 a one-frame flash (the exact user report)
//                                      >> 1 a sustained hole (e.g. the FPS bail killing the cover)
//   oracle_native_ls_exposure_by_gate  which gate blocked the cover, by `NATIVE_LS_GATE_*` code;
//                                      index 5 is the not-ours bucket and is expected to be nonzero
//                                      in any session with a fast travel
//   oracle_native_ls_exposure_last_stop_reason  BOOT_VIEW_STOP_REASON at the last exposure frame
//                                      (1 = release fade, 2 = FPS bail, 3 = world handoff)
//
// Frames where the native screen is not live go to `cover_after_release.rs`.
//
// Liveness: `LOADING_SCREEN_UPDATE_LAST_MS` is stamped by the CS::LoadingScreen::Update hook every
// frame the screen ticks. The window allows ~5 fps presents during loading (bd
// FPS-delta-confirmed-load2-20fps-load1-45fps) and stays far below the 1500 ms window-close quiet
// period of [`portrait_loadwin_tick`].
const NATIVE_LS_LIVE_FRESH_MS: u64 = 250;

/// Called once per Present on the game swapchain with the gate that decided this frame's cover.
/// Cheap by construction (a handful of relaxed atomics) -- it runs on the render thread.
///
/// `base` is the game module base, used only by the post-release mirror path below.
pub(crate) fn native_ls_exposure_record(base: usize, gate: usize) {
    use er_telemetry_core::counters::{
        BOOT_VIEW_STOP_REASON, LOADING_SCREEN_UPDATE_LAST_MS, NATIVE_LS_COVERED_FRAMES,
        NATIVE_LS_EXPOSURE_BY_GATE, NATIVE_LS_EXPOSURE_CUR_RUN, NATIVE_LS_EXPOSURE_FIRST_MS,
        NATIVE_LS_EXPOSURE_FRAMES, NATIVE_LS_EXPOSURE_LAST_GATE, NATIVE_LS_EXPOSURE_LAST_MS,
        NATIVE_LS_EXPOSURE_LAST_STOP_REASON, NATIVE_LS_EXPOSURE_MAX_RUN, NATIVE_LS_GATE_COUNT,
        NATIVE_LS_GATE_DREW,
    };
    let update_last = LOADING_SCREEN_UPDATE_LAST_MS.load(Ordering::SeqCst) as u64;
    let now_ms = crate::boot_view_epoch_ms().max(1);
    // Once: map this clock to the log's `[+Nms]` prefix (the earliest per-frame reader of it).
    log_clock_map_once();
    // Not live: hand the frame to the post-release watch (exclusive with the accounting below).
    if update_last == 0 || now_ms.saturating_sub(update_last) > NATIVE_LS_LIVE_FRESH_MS {
        // The game's loading screen is not on screen this frame; nothing to be exposed -- but
        // something may still be covering, which is a different question with its own oracles.
        cover_after_release_record(base, now_ms);
        return;
    }
    if gate == NATIVE_LS_GATE_DREW {
        NATIVE_LS_COVERED_FRAMES.fetch_add(1, Ordering::SeqCst);
        NATIVE_LS_EXPOSURE_CUR_RUN.store(0, Ordering::SeqCst);
        return;
    }
    // Whose loading screen is this? Gates 4 (composite declined) and 2 (`present_overlay.rs`'s
    // epoch fast-path, upstream of the composite) both report screens the cover never owned (fast
    // travel, death respawn, area transition); those are re-filed under the unowned gate. The
    // ownership predicate asks what is on screen, so it is the same for both gates.
    let gate = if (gate == er_telemetry_core::counters::NATIVE_LS_GATE_COVER_STOPPED
        || gate == er_telemetry_core::counters::NATIVE_LS_GATE_EPOCH_WORLD_LIVE)
        && !er_telemetry_core::counters::cover_owns_current_loading_screen()
    {
        er_telemetry_core::counters::NATIVE_LS_GATE_UNOWNED_LOAD
    } else {
        gate
    };
    let owned = gate != er_telemetry_core::counters::NATIVE_LS_GATE_UNOWNED_LOAD;
    let n = NATIVE_LS_EXPOSURE_FRAMES.fetch_add(1, Ordering::SeqCst) + 1;
    let run = NATIVE_LS_EXPOSURE_CUR_RUN.fetch_add(1, Ordering::SeqCst) + 1;
    NATIVE_LS_EXPOSURE_MAX_RUN.fetch_max(run, Ordering::SeqCst);
    NATIVE_LS_EXPOSURE_LAST_GATE.store(gate, Ordering::SeqCst);
    if owned {
        let owned_n = er_telemetry_core::counters::NATIVE_LS_EXPOSURE_OWNED_FRAMES
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        if owned_n == 1 {
            er_telemetry_core::counters::NATIVE_LS_EXPOSURE_OWNED_FIRST_MS
                .store(now_ms as usize, Ordering::SeqCst);
        }
    }
    let stop_reason = BOOT_VIEW_STOP_REASON.load(Ordering::SeqCst);
    NATIVE_LS_EXPOSURE_LAST_STOP_REASON.store(stop_reason, Ordering::SeqCst);
    NATIVE_LS_EXPOSURE_LAST_MS.store(now_ms as usize, Ordering::SeqCst);
    let _ = NATIVE_LS_EXPOSURE_FIRST_MS.compare_exchange(
        0,
        now_ms as usize,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    if gate < NATIVE_LS_GATE_COUNT {
        NATIVE_LS_EXPOSURE_BY_GATE[gate].fetch_add(1, Ordering::SeqCst);
    }
    // Log the first frame of each hole, not every frame: a sustained hole is one event, and the
    // Present hook must not turn a render stall into an IO storm.
    if run == 1 && owned {
        append_autoload_debug(format_args!(
            "NATIVE-LS EXPOSURE #{n}: the vanilla loading screen reached the screen at {now_ms}ms -- cover blocked by gate={gate} ({}) boot_view_stop_reason={stop_reason}",
            native_ls_gate_name(gate)
        ));
    } else if run == 1 {
        append_autoload_debug(format_args!(
            "native loading screen at {now_ms}ms is the GAME's (fast travel / death / area transition) -- the product cover does not cover these, so this is not an exposure defect (gate={gate} boot_view_stop_reason={stop_reason} frames_so_far={n})"
        ));
    }
}

pub(crate) fn native_ls_gate_name(gate: usize) -> &'static str {
    use er_telemetry_core::counters::{
        NATIVE_LS_GATE_COVER_STOPPED, NATIVE_LS_GATE_DREW, NATIVE_LS_GATE_EPOCH_WORLD_LIVE,
        NATIVE_LS_GATE_NATIVE_SUPPRESSED, NATIVE_LS_GATE_OVERLAY_DISABLED,
        NATIVE_LS_GATE_UNOWNED_LOAD,
    };
    match gate {
        NATIVE_LS_GATE_DREW => "drew",
        NATIVE_LS_GATE_OVERLAY_DISABLED => "overlay-disabled",
        NATIVE_LS_GATE_EPOCH_WORLD_LIVE => "epoch-world-live-skip",
        NATIVE_LS_GATE_NATIVE_SUPPRESSED => "native-windows-suppressed",
        NATIVE_LS_GATE_COVER_STOPPED => "cover-stopped-or-nothing-to-draw",
        NATIVE_LS_GATE_UNOWNED_LOAD => "not-ours-game-owned-loading-screen",
        _ => "unknown",
    }
}

/// Emit the exposure oracles. Called from the telemetry writer.
pub(crate) fn native_ls_exposure_write(body: &mut String) {
    use er_telemetry_core::counters::{
        NATIVE_LS_COVERED_FRAMES, NATIVE_LS_EXPOSURE_BY_GATE, NATIVE_LS_EXPOSURE_FIRST_MS,
        NATIVE_LS_EXPOSURE_FRAMES, NATIVE_LS_EXPOSURE_LAST_GATE, NATIVE_LS_EXPOSURE_LAST_MS,
        NATIVE_LS_EXPOSURE_LAST_STOP_REASON, NATIVE_LS_EXPOSURE_MAX_RUN, NATIVE_LS_GATE_COUNT,
    };
    push_json_usize(
        body,
        "oracle_native_ls_exposure_frames",
        NATIVE_LS_EXPOSURE_FRAMES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_exposure_owned_frames",
        er_telemetry_core::counters::NATIVE_LS_EXPOSURE_OWNED_FRAMES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_exposure_owned_first_ms",
        er_telemetry_core::counters::NATIVE_LS_EXPOSURE_OWNED_FIRST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_covered_frames",
        NATIVE_LS_COVERED_FRAMES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_exposure_max_run",
        NATIVE_LS_EXPOSURE_MAX_RUN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_exposure_first_ms",
        NATIVE_LS_EXPOSURE_FIRST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_exposure_last_ms",
        NATIVE_LS_EXPOSURE_LAST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_exposure_last_gate",
        NATIVE_LS_EXPOSURE_LAST_GATE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_exposure_last_stop_reason",
        NATIVE_LS_EXPOSURE_LAST_STOP_REASON.load(Ordering::SeqCst),
    );
    let gates = (0..NATIVE_LS_GATE_COUNT)
        .map(|g| {
            NATIVE_LS_EXPOSURE_BY_GATE[g]
                .load(Ordering::SeqCst)
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(",");
    body.push_str(&format!(
        "  \"oracle_native_ls_exposure_by_gate\": [{gates}],\n"
    ));
}
