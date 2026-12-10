//! Loading-bar family of the boot-progress cover: the phase walk and its substep labels, the
//! displayed fill, and the strip geometry, palette and text raster the bar is drawn with.

use super::*;
use er_game_base::fnv1a::fnv1a64;
use er_loading_bar_core::draw_text_rgb as boot_draw_text_rgb;

/// The phase sequence this load epoch publishes. Boot walks engine bring-up through the first world;
/// a character reload cannot replay any of that, so it publishes a strictly smaller sequence and its
/// visible `N/M` denominator shrinks accordingly.
pub(super) fn boot_view_phase_set() -> &'static er_loading_bar_core::PhaseSet {
    if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
        &er_loading_bar_core::RELOAD_PHASE_SET
    } else {
        &er_loading_bar_core::BOOT_PHASE_SET
    }
}
/// Fill edge the bar pauses at while the startup save picker holds the boot (the main menu phase, whose
/// creep tops out near here). `boot_view_progress` clamps the fill here while a pick is pending, then
/// lifts it the frame the pick clears the latch.
const BOOT_VIEW_SAVE_CHECK_PERMILLE: usize = 470;

// Strip geometry (pixels; text is the 5x7 font at 2x = 10x14): a hairline bar on a dark track near
// the bottom with a dim label above; the rest of the strip is black, matching the boot frames. The
// game's own loading-bar widget cannot be reused: its menu resources are not in memory until
// ~+12.7s and the DLL must not unpack assets from disk.
pub(crate) const BOOT_VIEW_GLYPH_H: usize = er_loading_bar_core::GLYPH_H;
/// Advance per character (5px glyph + 1px gap, pre-scale).
#[allow(dead_code)] // Retained: Glyph metric pair with the live BOOT_VIEW_GLYPH_H; kept so the two are read together.
pub(crate) const BOOT_VIEW_GLYPH_ADV: usize = er_loading_bar_core::GLYPH_ADV;
/// Hairline bar, like the game's own loading bar.
pub(super) const BOOT_VIEW_BAR_H: usize = 3;
/// Gap between the text row and the bar track.
pub(super) const BOOT_VIEW_TEXT_BAR_GAP: usize = 5;
/// Bottom padding row so the handoff marker never touches the strip edge.
const BOOT_VIEW_PAD_BOTTOM: usize = 3;
/// Total strip height: text row, gap, bar, bottom pad.
pub(super) fn boot_view_strip_height(text_scale: usize) -> usize {
    BOOT_VIEW_GLYPH_H * text_scale + BOOT_VIEW_TEXT_BAR_GAP + BOOT_VIEW_BAR_H + BOOT_VIEW_PAD_BOTTOM
}

pub(super) fn boot_view_text_scale(backbuffer_h: u32) -> usize {
    // Shared with the save picker's overlay so both surfaces size text alike.
    er_loading_bar_core::boot_text_scale(backbuffer_h as usize)
}
/// Strip width = backbuffer width * NUM/DEN (clamped to a sane minimum).
pub(super) const BOOT_VIEW_STRIP_W_NUM: u32 = 19;
pub(super) const BOOT_VIEW_STRIP_W_DEN: u32 = 25;
pub(super) const BOOT_VIEW_STRIP_MIN_W: u32 = 220;
/// Strip top edge = backbuffer height * NUM/DEN (near the bottom, where the game's own bar lives).
pub(super) const BOOT_VIEW_STRIP_Y_NUM: u32 = 91;
pub(super) const BOOT_VIEW_STRIP_Y_DEN: u32 = 100;

// Palette (R, G, B): off-white fill over a near-black track, dim warm-grey text, black elsewhere.
pub(super) const BOOT_VIEW_RGB_BLACK: [u8; 3] = [0, 0, 0];
pub(super) const BOOT_VIEW_RGB_TRACK: [u8; 3] = [26, 26, 26];
pub(super) const BOOT_VIEW_RGB_FILL: [u8; 3] = [226, 223, 214];
const BOOT_VIEW_RGB_TEXT: [u8; 3] = [150, 147, 138];

/// True once `phase`'s semaphore has asserted for the current epoch. Pure atomic/pointer reads,
/// safe from the render thread. Keyed on phase identity, not table index, so the boot and reload
/// sequences cannot drift apart.
fn boot_phase_reached(phase: er_loading_bar_core::LoadPhase) -> bool {
    use er_loading_bar_core::LoadPhase as P;
    let reload = BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD;
    let quick_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    match phase {
        // Drawing at all proves the present hook + game swapchain are live.
        P::StartingUp => true,
        // A reload epoch exists because a slot was confirmed; the rearm is that confirmation.
        P::SwitchConfirmed => true,
        P::GameSystems => game_man_ptr_or_null() != 0,
        // The title menu starts acquiring its Scaleform resources (~12.7s), right after GameMan.
        P::AcquiringAssets => TITLE_MENU_RESOURCE_ACQUIRE_HITS.load(Ordering::SeqCst) != 0,
        // The .gfx file-open counter climbs to ~113 across the load; ascending thresholds spread
        // these two labels through it.
        P::OpeningMenuUi => TITLE_SCALEFORM_FILE_OPEN_HITS.load(Ordering::SeqCst) >= 30,
        P::BuildingMenuUi => TITLE_SCALEFORM_FILE_OPEN_HITS.load(Ordering::SeqCst) >= 70,
        // Returning to TITLE: the switch wrote menuData+0x5d and the quickload FSM left the confirm.
        P::ReturningToTitle => quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED,
        P::TitleReady => {
            if reload {
                // The switch FSM owns this on a reload. The boot-only press start / fade-in-skip
                // latches below are sticky for the whole process and would assert instantly.
                quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN
            } else {
                // Press start is bound (~40s, the title is up internally), or the fade-in skip fired.
                TITLE_PRESS_START_BIND_HITS.load(Ordering::SeqCst) != 0
                    || TITLE_FADEIN_SKIP_FIRED.load(Ordering::SeqCst)
                        != TITLE_OWNER_SCAN_START_ADDRESS
            }
        }
        P::PreparingSave => {
            if reload {
                quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
            } else {
                // Menu opened internally: the own-stepper latch, or the network-check shortcircuit
                // (~10ms after the natural menu-open on the product path).
                PRODUCT_CORE_LAST_MENU_OPENED_LATCH.load(Ordering::SeqCst) != 0
                    || NETWORK_CHECK_SHORTCIRCUIT_COUNT.load(Ordering::SeqCst) != 0
            }
        }
        P::LoadingSave => boot_view_load_confirmed_this_epoch(),
        // Epoch-relative (the epoch reset clears their counters). The boot epoch also gates on a
        // load request so the boot-to-title loading screen cannot fill the bar.
        P::BuildingWorld | P::StreamingWorld | P::FinalizingWorld | P::EnteringWorld => {
            (reload || boot_view_load_flow_requested()) && boot_world_phase_reached(phase)
        }
    }
}

/// The world-load phases, keyed off the game's native CS::LoadingScreen so they assert on every load
/// path (normal autoload and own-menu switch), independent of the profile-table build. Pure atomic
/// reads; safe from the render thread.
fn boot_world_phase_reached(phase: er_loading_bar_core::LoadPhase) -> bool {
    use er_loading_bar_core::LoadPhase as P;
    let update_hits = LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst);
    let progress = LOADING_SCREEN_BAR_PROGRESS_PERMILLE.load(Ordering::SeqCst);
    let close_hits = LOADING_SCREEN_CLOSE_SENT_HITS.load(Ordering::SeqCst);
    match phase {
        P::BuildingWorld => update_hits != 0,
        P::StreamingWorld => progress > 0,
        P::FinalizingWorld => progress >= 500,
        // Gauge near-complete, or a close on a finished (or absent) gauge. A reload's loading
        // screen sends a close at gauge frame 1/500, so a bare `close_hits != 0` fires early (run
        // samechar-3x-threedll-20260730-082930: fill jumped 48% -> 91% ~1s into the reload).
        P::EnteringWorld => {
            let max_frame = LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst);
            let cur_frame = LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst);
            progress >= 900 || (close_hits != 0 && np::gauge_done(cur_frame, max_frame))
        }
        _ => false,
    }
}

pub(super) fn boot_view_progress() -> (usize, usize) {
    boot_view_rearm_for_first_load_request_if_needed();
    let set = boot_view_phase_set();
    // Highest phase with evidence, then downward closure over 0..=highest: the sequence is ordered,
    // so reaching phase k proves every earlier phase.
    //
    // Epoch fence: the game thread's epoch reset zeroes the mask and the `LOADING_SCREEN_*` counters
    // while this samples on the render thread, so a sample of the outgoing load must not store its
    // mask after the reset (run br-20260905-221201-969c: three switches inherited `mask 0x1ff`,
    // `0x7f` and `0x3`).
    let epoch_at_sample = BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst);
    let mut highest = 0usize;
    for i in 0..set.len() {
        if boot_phase_reached(set.phase(i)) {
            highest = i;
        }
    }
    // A frame can straddle the epoch swap; masking to the active set's width keeps `idx` in range.
    let set_mask = (1usize << set.len()) - 1;
    let prev_mask = BOOT_VIEW_REACHED_MASK.load(Ordering::SeqCst) & set_mask;
    let mask = prev_mask | ((1usize << (highest + 1)) - 1);
    let idx = ((usize::BITS - 1 - mask.max(1).leading_zeros()) as usize).min(set.main_total());
    let now_ms = boot_view_epoch_ms();
    if mask != prev_mask && BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst) == epoch_at_sample {
        BOOT_VIEW_REACHED_MASK.store(mask, Ordering::SeqCst);
        for i in 0..set.len() {
            if mask & (1 << i) != 0 && prev_mask & (1 << i) == 0 {
                append_autoload_debug(format_args!(
                    "boot-view: milestone -> {} (idx {i}/{}, mask 0x{mask:x})",
                    set.label(i),
                    set.main_total(),
                ));
            }
        }
    }
    if BOOT_VIEW_MILESTONE_IDX.swap(idx, Ordering::SeqCst) != idx {
        BOOT_VIEW_IDX_CHANGED_MS.store(now_ms, Ordering::SeqCst);
    }
    let base = set.base_permille(idx);
    let next = set.next_permille(idx);
    let gap = next.saturating_sub(base);
    // Substep-driven fill: the active phase's substeps are RAM semaphores. `sub_i` is 1-based (the
    // substep in progress), so `sub_i - 1` is the count completed.
    let (_, sub_i, sub_max) = boot_view_phase_submilestone(set.phase(idx));
    let done = sub_i.saturating_sub(1).min(sub_max);
    let sub_fill = base + gap * done / sub_max.max(1);
    // Never estimate from a clock: a stalled phase must look stalled. A phase with no substeps holds
    // at its base, labelled `<phase-specific label> 1/1`.
    let pm = sub_fill.min(next).min(1000);
    // While the startup save picker holds the boot, pause at the preparing-save edge.
    let pm = if missing_save_selection_pending() {
        pm.min(BOOT_VIEW_SAVE_CHECK_PERMILLE)
    } else {
        pm
    };
    // World-load tail: drive the fill from the game's Gauge_3 progress, mapped above this epoch's
    // building-world floor. Triggered by the phase walk, not the handoff latch, which can assert
    // within a frame of a reload arming.
    let native = LOADING_SCREEN_BAR_PROGRESS_PERMILLE
        .load(Ordering::SeqCst)
        .min(1000);
    let world_idx = set
        .index_of(er_loading_bar_core::LoadPhase::BuildingWorld)
        .unwrap_or(0);
    let pm = if idx >= world_idx || native > 0 {
        let floor = set.base_permille_of(er_loading_bar_core::LoadPhase::BuildingWorld);
        pm.max(floor + native * (1000 - floor) / 1000)
    } else {
        pm
    };
    // Monotonic display: an idx re-latch or timer wobble must never walk the bar backwards.
    let shown = BOOT_VIEW_LAST_PERMILLE
        .fetch_max(pm, Ordering::SeqCst)
        .max(pm);
    (idx, shown)
}

/// Is a Terms of Service prompt on screen right now? The ToS ctor hook latches the object and its
/// vtable; the object still carrying that vtable is the prompt alive. `safe_read_usize` tolerates
/// the read landing on freed memory after teardown.
pub(super) fn boot_view_tos_prompt_is_live() -> bool {
    let this = er_title_flow::POLICY_TOS_TITLE_LAST_THIS.load(Ordering::SeqCst);
    let vtable = er_title_flow::POLICY_TOS_TITLE_LAST_VTABLE.load(Ordering::SeqCst);
    if this == 0 || this == TITLE_OWNER_SCAN_START_ADDRESS || vtable == 0 {
        return false;
    }
    let live = unsafe { crate::safe_read_usize(this) };
    live == Some(vtable)
}

pub(super) fn boot_view_label_hash(text: &str) -> usize {
    fnv1a64(text.as_bytes()) as usize
}

fn boot_view_single_submilestone(label: &'static str) -> (&'static str, usize, usize) {
    (label, 1, 1)
}

fn boot_view_counter_submilestone(
    label: &'static str,
    current: usize,
    max: usize,
    fallback: &'static str,
) -> (&'static str, usize, usize) {
    if current == 0 || max == 0 {
        boot_view_single_submilestone(fallback)
    } else {
        (label, current.min(max), max)
    }
}

fn boot_view_first_pending_substep(
    substeps: &[(bool, &'static str)],
) -> (&'static str, usize, usize) {
    let total = substeps.len().max(1);
    for (idx, (ok, label)) in substeps.iter().enumerate() {
        if !*ok {
            return (*label, idx + 1, total);
        }
    }
    ("COMPLETE", total, total)
}

fn boot_view_world_gauge_submilestone(fallback: &'static str) -> (&'static str, usize, usize) {
    let current = LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst);
    let max = LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst);
    if LOADING_SCREEN_BAR_ENABLED.load(Ordering::SeqCst) != 0 && max != 0 {
        ("WORLD LOADING", current.min(max), max)
    } else {
        boot_view_single_submilestone(fallback)
    }
}

fn boot_view_entering_world_submilestone() -> (&'static str, usize, usize) {
    let request_code = SWITCH_ORACLE_REQUEST_CODE.load(Ordering::SeqCst);
    let mms_step = SWITCH_ORACLE_MMS_STEP.load(Ordering::SeqCst);
    let current_epoch = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
    let bar_terminal = LOADING_SCREEN_BAR_PROGRESS_PERMILLE.load(Ordering::SeqCst) >= 998
        || (LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst) != 0
            && LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst)
                >= LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst));
    let ls730_held = SWITCH_ORACLE_LOADING_FIELD10.load(Ordering::SeqCst) != 0;
    let ls731_clear = SWITCH_ORACLE_LOADING_FIELD11.load(Ordering::SeqCst) == 0;
    let loading_close_sent = LOADING_SCREEN_CLOSE_SENT.load(Ordering::SeqCst) != 0
        || SWITCH_ORACLE_LOADING_FIELD11.load(Ordering::SeqCst) != 0;
    // The two post-finish InGameStep stages ride here, as substeps of the phase they belong to.
    let request_started = request_code >= INGAMESTEP_REQUEST_CODE_MAP_FINISH;
    let request_stable = request_code >= INGAMESTEP_REQUEST_CODE_IN_WORLD;
    let menu_job_present = SWITCH_ORACLE_MENU_JOB_PRESENT.load(Ordering::SeqCst) != 0;
    let player_present = SWITCH_ORACLE_PLAYER_PRESENT.load(Ordering::SeqCst) != 0;
    let movemap_done = request_stable || mms_step >= MOVEMAPSTEP_STEP_FINISH_INDEX;
    let movement_proven = CAN_MOVE_CONFIRMED.load(Ordering::SeqCst)
        && MOVE_PROBE_EPOCH.load(Ordering::SeqCst) == current_epoch;
    if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
        boot_view_first_pending_substep(&[
            (bar_terminal, "LOAD BAR FULL"),
            (ls730_held, "LOAD SCREEN UP"),
            (ls731_clear, "CLOSE HANDSHAKE"),
            (movemap_done, "MAP STEP DONE"),
            (request_stable, "WORLD HANDOFF"),
            (menu_job_present, "GAME UI LIVE"),
            (player_present, "PLAYER IN WORLD"),
            (movement_proven, "CAN MOVE"),
        ])
    } else {
        boot_view_first_pending_substep(&[
            (bar_terminal, "LOAD BAR FULL"),
            (loading_close_sent, "CLOSING SCREEN"),
            (request_started, "MAP LOAD SENT"),
            (movemap_done, "MAP STEP DONE"),
            (request_stable, "WORLD HANDOFF"),
            (menu_job_present, "GAME UI LIVE"),
            (player_present, "PLAYER IN WORLD"),
            (movement_proven, "CAN MOVE"),
        ])
    }
}

fn boot_view_load_save_submilestone() -> (&'static str, usize, usize) {
    if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
        // Process-sticky counters, read as deltas since this epoch's rearm.
        boot_view_first_pending_substep(&[
            (
                SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_COUNT.load(Ordering::SeqCst) != 0,
                "SAVE SELECTED",
            ),
            (
                boot_view_epoch_delta(
                    &SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT,
                    &BOOT_VIEW_FRESH_DESER_BASELINE,
                ),
                "READING SAVE",
            ),
            (
                boot_view_epoch_delta(
                    &SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT,
                    &BOOT_VIEW_CONTINUE_ALLOW_BASELINE,
                ),
                "LOAD CONFIRMED",
            ),
        ])
    } else {
        let table_seen = PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst)
            > BOOT_VIEW_LOADSCREEN_TABLE_BASELINE.load(Ordering::SeqCst);
        boot_view_first_pending_substep(&[
            (
                SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst) != 0
                    || TFC_CONTINUE_FIRED.load(Ordering::SeqCst) != 0
                    || LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst) != 0,
                "LOAD CONFIRMED",
            ),
            (table_seen, "SCREEN DATA READY"),
        ])
    }
}

/// Starting up (phase 0) sub-progression: the render bring-up chain, each step a semaphore our own
/// present path sets. Each predicate ORs in every later signal so the step stays monotonic when a
/// path is skipped (no self-present pump on Wine). Labels are 5x7 font-safe (uppercase A-Z + space).
fn boot_view_starting_up_submilestone() -> (&'static str, usize, usize) {
    use er_telemetry_core::counters as c;
    let swapchain = c::GAME_SWAPCHAIN.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_INSTALLED.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_SWAPCHAIN_FOUND_MS.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0;
    let device = BOOT_VIEW_DRAW_STATE.load(Ordering::SeqCst) == 1
        || BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0;
    let cover = BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0;
    let engine_frames = c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_PUMP_STOP_REASON.load(Ordering::SeqCst) == 1;
    let steps: [(bool, &'static str); 4] = [
        (swapchain, "SWAPCHAIN"),
        (device, "RENDER DEVICE"),
        (cover, "COVER LIVE"),
        (engine_frames, "ENGINE FRAMES"),
    ];
    let mut current = steps.len();
    for (i, (ok, _)) in steps.iter().enumerate() {
        if !*ok {
            current = i + 1;
            break;
        }
    }
    (steps[current - 1].1, current, steps.len())
}

/// Game systems (phase 1) sub-progression: the game's top-level boot state machine,
/// CS::CSSystemStep. `current_state` (0..20 of CSSystemStepState, u32 low dword) names the subsystem
/// the boot thread is constructing. A null global or out-of-range value falls back to the coarse
/// label. RVA/state names from the Ghidra 1.16.2 dump (CSSystemStep ctor @0x140dec7c0, singleton
/// @base+0x3d85680 -- 2.7.2.0 base+0x3d8c720) and the game's 21-entry StepperFn table (initializer
/// 0x1400b16f0); the offset is measured, see `er_game_base::rva::CS_SYSTEM_STEP_CURRENT_STATE_OFFSET`.
/// The Wait* states map to the ctor child steps (res/file/pad/sound/graphics). InitBootN/WaitBootN
/// pairs are early core-boot sub-phases whose per-index subsystem was not statically pinned.
const BOOT_SYS_STEP_GLOBAL_RVA: usize = er_game_base::rva::CS_SYSTEM_STEP_GLOBAL_RVA;
const BOOT_SYS_STEP_STATE_OFFSET: usize = er_game_base::rva::CS_SYSTEM_STEP_CURRENT_STATE_OFFSET;
const BOOT_SYS_STEP_STATE_COUNT: usize = 21;
const BOOT_SYS_STEP_SUBLABELS: [&str; BOOT_SYS_STEP_STATE_COUNT] = [
    "SYSTEM INIT",     // 0  Init
    "CORE BOOT 1",     // 1  InitBoot1
    "CORE BOOT 1",     // 2  WaitBoot1
    "CORE BOOT 2",     // 3  InitBoot2
    "CORE BOOT 2",     // 4  WaitBoot2
    "CORE BOOT 3",     // 5  InitBoot3
    "CORE BOOT 3",     // 6  WaitBoot3
    "CORE BOOT 4",     // 7  InitBoot4
    "CORE BOOT 4",     // 8  WaitBoot4
    "CORE BOOT 5",     // 9  InitBoot5
    "CORE BOOT 5",     // 10 WaitBoot5
    "GAME FLOW INIT",  // 11 InitGameFlow
    "GAME FLOW WAIT",  // 12 WaitGameFlow
    "GAME FLOW DONE",  // 13 FinishGameFlow
    "PRE GRAPHICS",    // 14 WaitPreGraphics
    "GRAPHICS UP",     // 15 WaitGraphics
    "INPUT DEVICES",   // 16 WaitPad
    "RESOURCE SYSTEM", // 17 WaitRes
    "SOUND SYSTEM",    // 18 WaitSound
    "FILE SYSTEM",     // 19 WaitFile
    "SYSTEMS READY",   // 20 Finish
];

fn boot_view_game_systems_submilestone() -> (&'static str, usize, usize) {
    let total = BOOT_SYS_STEP_STATE_COUNT - 1; // 20 (Finish)
    let state = crate::game_module_base()
        .ok()
        .and_then(|base| unsafe {
            crate::safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                BOOT_SYS_STEP_GLOBAL_RVA,
                "BOOT_SYS_STEP_GLOBAL_RVA",
            ))
        })
        .filter(|instance| *instance >= 0x10000)
        .and_then(|instance| unsafe {
            crate::safe_read_usize(instance + BOOT_SYS_STEP_STATE_OFFSET)
        })
        .map(|v| v & 0xffff_ffff);
    match state {
        Some(s) if s < BOOT_SYS_STEP_STATE_COUNT => (BOOT_SYS_STEP_SUBLABELS[s], s, total),
        _ => boot_view_single_submilestone("GAME CORE UP"),
    }
}

/// Switching save (reload phase 0): no finer RAM granularity exists before the return-title request.
fn boot_view_switch_confirmed_submilestone() -> (&'static str, usize, usize) {
    boot_view_single_submilestone("SLOT CONFIRMED")
}

/// Returning to title (reload) sub-progression: the menuData+0x5d teardown request we write, then
/// the quickload FSM observing the title owner.
fn boot_view_returning_to_title_submilestone() -> (&'static str, usize, usize) {
    let quick_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    boot_view_first_pending_substep(&[
        (
            ENDING_REQUEST_SET.load(Ordering::SeqCst) != 0,
            "TEARDOWN REQUEST",
        ),
        (
            quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN,
            "WORLD RELEASED",
        ),
    ])
}

/// Sub-progression for the active phase, keyed on phase identity. A phase without RAM granularity
/// exposes one phase-specific substep (`<label> 1/1`).
pub(super) fn boot_view_phase_submilestone(
    phase: er_loading_bar_core::LoadPhase,
) -> (&'static str, usize, usize) {
    use er_loading_bar_core::LoadPhase as P;
    match phase {
        P::StartingUp => boot_view_starting_up_submilestone(),
        P::GameSystems => boot_view_game_systems_submilestone(),
        P::AcquiringAssets => boot_view_counter_submilestone(
            "MENU FILES",
            TITLE_MENU_RESOURCE_ACQUIRE_HITS.load(Ordering::SeqCst),
            38,
            "MENU FILES",
        ),
        P::OpeningMenuUi => boot_view_counter_submilestone(
            "UI FILES",
            TITLE_SCALEFORM_FILE_OPEN_HITS.load(Ordering::SeqCst),
            113,
            "UI FILES",
        ),
        P::BuildingMenuUi => boot_view_counter_submilestone(
            "UI BUILD",
            TITLE_SCALEFORM_RESOURCE_CTOR_HITS.load(Ordering::SeqCst),
            112,
            "UI BUILD",
        ),
        P::SwitchConfirmed => boot_view_switch_confirmed_submilestone(),
        P::ReturningToTitle => boot_view_returning_to_title_submilestone(),
        P::TitleReady => {
            if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
                // The boot latches below are process-sticky; the switch FSM is the reload's evidence.
                boot_view_single_submilestone("TITLE OWNER UP")
            } else {
                boot_view_first_pending_substep(&[
                    (
                        TITLE_PRESS_START_BIND_HITS.load(Ordering::SeqCst) != 0,
                        "PRESS START",
                    ),
                    (
                        TITLE_FADEIN_SKIP_FIRED.load(Ordering::SeqCst)
                            != TITLE_OWNER_SCAN_START_ADDRESS,
                        "TITLE UP",
                    ),
                ])
            }
        }
        P::PreparingSave => {
            if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
                boot_view_single_submilestone("AUTOLOAD HANDOFF")
            } else {
                // The Terms of Service prompt blocks this phase (run br-20260913-041749-def1: the
                // game asked for `06_000_TermOfService_BNE` after the other substeps latched).
                boot_view_first_pending_substep(&[
                    (
                        PRODUCT_CORE_LAST_MENU_OPENED_LATCH.load(Ordering::SeqCst) != 0,
                        "MENU OPEN",
                    ),
                    (
                        NETWORK_CHECK_SHORTCIRCUIT_COUNT.load(Ordering::SeqCst) != 0,
                        "NETWORK CHECK",
                    ),
                    (
                        // Liveness, not `POLICY_TOS_TITLE_WRAPPER_HITS`, which only counts up.
                        !boot_view_tos_prompt_is_live(),
                        "TERMS OF SERVICE",
                    ),
                ])
            }
        }
        P::LoadingSave => boot_view_load_save_submilestone(),
        P::BuildingWorld => boot_view_world_gauge_submilestone("LOAD SCREEN"),
        P::StreamingWorld | P::FinalizingWorld => {
            boot_view_world_gauge_submilestone("WORLD LOADING")
        }
        P::EnteringWorld => boot_view_entering_world_submilestone(),
    }
}

pub(super) fn boot_draw_text(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    text: &str,
    scale: usize,
) {
    boot_draw_text_rgb(buf, w, h, x, y, text, BOOT_VIEW_RGB_TEXT, scale);
}

pub(super) fn boot_draw_text_shadowed(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    text: &str,
    scale: usize,
) {
    boot_draw_text_rgb(
        buf,
        w,
        h,
        x.saturating_add(scale),
        y.saturating_add(scale),
        text,
        BOOT_VIEW_RGB_BLACK,
        scale,
    );
    boot_draw_text(buf, w, h, x, y, text, scale);
}
