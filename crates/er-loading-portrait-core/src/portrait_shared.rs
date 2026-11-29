use crate::prelude::*;
use er_game_base::fnv1a::{fnv1a64, fnv1a64_extend};

// Shared portrait helpers used by the capture pipeline and its hosts: the per-window reset,
// the depth-mask invalidation, and the publish-acceptance classifiers.

/// FNV-1a 64 over a character name's UTF-16 units (le bytes), truncated to usize: the portrait
/// identity tag, stamped at the build kick, copied beside the bridge at publish, compared at the
/// own-menu-switch rearm. 0 is reserved for "unknown/empty".
pub fn portrait_name_hash_utf16(units: &[u16]) -> usize {
    if units.is_empty() {
        return 0;
    }
    let mut h = fnv1a64(b"");
    for unit in units {
        h = fnv1a64_extend(h, &unit.to_le_bytes());
    }
    (h as usize).max(1)
}

/// Name-hash of a ProfileSummary record (name UTF-16 units at record+0). Game-thread only (guarded
/// game-memory read through the host seam). 0 = empty/unreadable name.
///
/// # Safety
///
/// Any address is accepted (every read is `safe_read_*`). Game thread only: the game rewrites the
/// record as a save deserializes, so another thread reads a torn name.
pub unsafe fn portrait_record_name_hash(record: usize) -> usize {
    let (units, len) = unsafe { read_utf16_name_units(record) };
    portrait_name_hash_utf16(&units[..len])
}

/// Name-hash of save `slot`'s ProfileSummary record (same record addressing as
/// `read_loading_screen_stats`). Game-thread only. 0 = unknown (no gdm/summary, bad slot, empty name).
///
/// # Safety
///
/// `slot` is range-checked. Game thread only, as `portrait_record_name_hash`.
pub unsafe fn portrait_slot_name_hash(slot: i32) -> usize {
    if !(0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&slot) {
        return 0;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let gdm = game_data_man_ptr_or_null();
    if !valid(gdm) {
        return 0;
    }
    let summary = unsafe { safe_read_usize(gdm + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(0);
    if !valid(summary) {
        return 0;
    }
    let rec = profile_summary_record_address(summary, slot as usize);
    unsafe { portrait_record_name_hash(rec) }
}

/// Close the loading-portrait window: clear the published head so a later window cannot flash the
/// previous character, drop the RT/depth pins (the next renderers are new objects), and hand the
/// teardown-spared renderer to the orphan slot so it is deleted rather than leaked. Idempotent.
///
/// `portrait_loadwin_try_release_window_state` calls it after every window that is not a switch
/// in flight, once the cover has released (the cover draws the head through its release fade).
/// The next switch then starts head-less (~2.3 s to the first publish) instead of bridging: a head
/// that survives into gameplay is what a spurious cover can put back on screen.
///
/// An outstanding provisional hold (`PORTRAIT_BRIDGE_HOLD_PROVISIONAL`) keeps the bridge and crop
/// envelope, as `..._for_switch` does, so the switch's return-to-title window cannot drop the head
/// the confirm press decided to keep. Every other per-window pin and latch resets.
pub fn loading_portrait_window_reset(reason: &str) {
    let hold_bridge = PORTRAIT_BRIDGE_HOLD_PROVISIONAL.load(Ordering::SeqCst) != 0;
    loading_portrait_window_reset_inner(reason, hold_bridge)
}

/// Own-menu-switch variant: if the incoming identity (slot + ProfileSummary name hash) matches the
/// published head's tag, keep the bridge and crop envelope across the rearm so a same-character
/// reload shows the held head from frame one. A mismatch, or an unknown identity on either side,
/// clears.
///
/// # Safety
///
/// The only game access is a guarded read of the incoming slot's record, so any `selected_slot`
/// is accepted (a bad one hashes to 0 and clears). Game thread only: it is ordered against the
/// publish path by thread, not by a lock.
pub unsafe fn loading_portrait_window_reset_for_switch(selected_slot: i32, reason: &str) {
    // LOADING_BG_PORTRAIT_RGBA_VERSION never resets, so "published yet" needs this window's
    // baseline.
    er_telemetry_core::counters::LS_PORTRAIT_REJECT_PUBLISH_BASELINE.store(
        LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    // An unproven head gets one window. A hold still outstanding here rode the whole last window
    // without publishing or being revoked, and its predicate compares the record with itself, so
    // re-taking it would let one stale head own every later window. Not a time threshold: nothing
    // measured separates "still waiting" from "never coming" inside a window.
    let outstanding_hold = PORTRAIT_BRIDGE_HOLD_PROVISIONAL.swap(0, Ordering::SeqCst);
    if outstanding_hold != 0 {
        let n = PORTRAIT_BRIDGE_HOLD_UNPROVEN.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "loading-portrait: bridge hold UNPROVEN #{n} -- the previous window rode the held head (slot_tag={outstanding_hold}) start to finish without publishing its own frame and without being revoked; refusing to hold it a second window"
        ));
    }
    let incoming_hash = unsafe { portrait_slot_name_hash(selected_slot) };
    let incoming_slot_tag = if (0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&selected_slot) {
        (selected_slot + 1) as usize
    } else {
        0
    };
    let published_slot = LS_PORTRAIT_PUBLISHED_SLOT.load(Ordering::SeqCst);
    let published_hash = LS_PORTRAIT_PUBLISHED_NAME_HASH.load(Ordering::SeqCst);
    let have_head = PROFILE_HAVE_KEYED_FRAME.load(Ordering::SeqCst) != 0;
    let hold = outstanding_hold == 0
        && crate::portrait_identity::same_identity_bridge_hold(
            have_head,
            incoming_slot_tag,
            incoming_hash,
            published_slot,
            published_hash,
        );
    if hold {
        let n = PORTRAIT_BRIDGE_SAME_IDENTITY_HOLDS.fetch_add(1, Ordering::SeqCst) + 1;
        // Provisional until the face fingerprint arrives at the first build kick
        // (`loading_portrait_bridge_hold_face_check`).
        PORTRAIT_BRIDGE_HOLD_PROVISIONAL.store(incoming_slot_tag, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "loading-portrait: same-identity bridge HOLD #{n} across switch rearm (slot_tag={incoming_slot_tag} name_hash=0x{incoming_hash:x}) -- PROVISIONAL: keeping published head + crop envelope until this window publishes its own frame or the face fingerprint revokes it"
        ));
    }
    loading_portrait_window_reset_inner(reason, hold);
}

/// Drop the published head and the frozen crop envelope: after this the loading screen has no
/// portrait to draw until something publishes a new one. Shared by the window reset and a hold
/// revocation, which is the same clear run once the evidence arrives.
fn loading_portrait_drop_published_bridge() {
    if let Ok(mut g) = LOADING_BG_PORTRAIT_RGBA.lock() {
        *g = None;
    }
    PROFILE_HAVE_KEYED_FRAME.store(0, Ordering::SeqCst);
    LS_PORTRAIT_PUBLISHED_SLOT.store(0, Ordering::SeqCst);
    LS_PORTRAIT_PUBLISHED_NAME_HASH.store(0, Ordering::SeqCst);
    // Re-seed the crop envelope, frozen after PORTRAIT_CROP_SEED_N frames, for the next silhouette.
    PORTRAIT_CROP_MINX.store(usize::MAX, Ordering::SeqCst);
    PORTRAIT_CROP_MINY.store(usize::MAX, Ordering::SeqCst);
    PORTRAIT_CROP_MAXX.store(0, Ordering::SeqCst);
    PORTRAIT_CROP_MAXY.store(0, Ordering::SeqCst);
    PORTRAIT_CROP_SEED_FRAMES.store(0, Ordering::SeqCst);
    // Growth events belong to one window's settle.
    PORTRAIT_CROP_GROWTH_EVENTS.store(0, Ordering::SeqCst);
}

/// Resolve an outstanding provisional bridge hold against the build kick's record-vs-preview face
/// fingerprint. Returns true when the hold was revoked. Game thread (the caller has just read the
/// record); no-op when no hold is outstanding. See [`crate::portrait_identity::bridge_hold_face_verdict`]
/// for why only this signal can refute the record.
///
/// Racing the publish worker is benign: a publish first clears the latch (no-op here), and a
/// publish right after a revocation is this window's own fresh frame.
pub fn loading_portrait_bridge_hold_face_check(
    kick_slot: i32,
    record_face_hash: usize,
    preview_face_hash: usize,
) -> bool {
    let held = PORTRAIT_BRIDGE_HOLD_PROVISIONAL.load(Ordering::SeqCst);
    let verdict = crate::portrait_identity::bridge_hold_face_verdict(
        held,
        kick_slot,
        record_face_hash,
        preview_face_hash,
    );
    if !verdict.revokes() {
        return false;
    }
    // Clear the latch first, so a second kick for the same slot is not a second revocation.
    if PORTRAIT_BRIDGE_HOLD_PROVISIONAL.swap(0, Ordering::SeqCst) == 0 {
        return false;
    }
    loading_portrait_drop_published_bridge();
    invalidate_portrait_depth_mask();
    let n = PORTRAIT_BRIDGE_HOLD_REVOCATIONS.fetch_add(1, Ordering::SeqCst) + 1;
    append_autoload_debug(format_args!(
        "loading-portrait: bridge hold REVOKED #{n} at build kick slot={kick_slot} -- record face hash 0x{record_face_hash:x} != preview 0x{preview_face_hash:x}, so the held head is not the incoming character; dropped the published head + crop envelope (this loading screen shows NO portrait until one publishes, which is correct -- a wrong face is worse than none)"
    ));
    true
}

/// A publish of this window's own frame supersedes any provisional hold. Called only from the
/// depth-keyed worker publish (what `PORTRAIT-LOADWIN VERDICT`'s `publishes=` counts); the two
/// color-only bridge writers build from the same possibly-wrong record and do not clear it.
pub fn loading_portrait_bridge_hold_superseded_by_publish() {
    PORTRAIT_BRIDGE_HOLD_PROVISIONAL.store(0, Ordering::SeqCst);
}

fn loading_portrait_window_reset_inner(reason: &str, hold_bridge: bool) {
    // Bump the generation first: an in-flight worker job sees it and discards its old-window head.
    PORTRAIT_PIPELINE_GEN.fetch_add(1, Ordering::SeqCst);
    // Then drain in-flight jobs (up to ~15ms) so no worker publishes while the state below clears.
    // This runs off the render thread.
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(15);
        while PORTRAIT_JOB_INFLIGHT.load(Ordering::SeqCst) != 0
            && std::time::Instant::now() < deadline
        {
            std::thread::yield_now();
        }
    }
    // Drop the published head when the load completes: a kept head was baked into the next
    // window's background and showed the previous character for the whole next load. The next
    // window starts head-less (~0.5s), which beats a wrong head. A same-identity hold keeps only
    // the bridge, its tag and the crop envelope; everything below still resets.
    if !hold_bridge {
        loading_portrait_drop_published_bridge();
    }
    PROFILE_BAKE_RGBA_CAPTURED.store(0, Ordering::SeqCst);
    PROFILE_LOADSCREEN_TABLE_OWNED.store(0, Ordering::SeqCst);
    stats_text_window_reset();
    PROFILE_RT_PIN.store(0, Ordering::SeqCst);
    PROFILE_DEPTH_PIN.store(0, Ordering::SeqCst);
    // Honest tear scores differ per character (speckled textures ~40, smooth skin ~3).
    PROFILE_TEAR_EMA.store(0, Ordering::SeqCst);
    // A dropped spared renderer leaks: its offscreen draw task keeps filling the 192-slot GX command
    // queue (overflow at 0x1aee465, ~switch #4). Off the game thread, so stash it in the orphan slot
    // for the teardown-spare hook to delete via CSDelayDeleteMan.
    let prev_spared = LOADING_BG_PORTRAIT_SPARED_RENDERER.swap(0, Ordering::SeqCst);
    if prev_spared != 0 {
        PROFILE_SPARE_ORPHAN.store(prev_spared, Ordering::SeqCst);
    }
    PROFILE_SPARE_CANDIDATE.store(0, Ordering::SeqCst);
    PORTRAIT_ANIM_BIND_STATE.store(0, Ordering::SeqCst);
    PORTRAIT_ANIM_BOUND_RENDERER.store(0, Ordering::SeqCst);
    PORTRAIT_ANIM_BOUND_LOC.store(0, Ordering::SeqCst);
    PORTRAIT_KICK_SLOT_KEY.store(0, Ordering::SeqCst);
    PORTRAIT_KICK_RENDERER.store(0, Ordering::SeqCst);
    // Release the window's target and its evidence rank, or a later switch would keep this face.
    PORTRAIT_WINDOW_TARGET_SLOT.store(0, Ordering::SeqCst);
    PORTRAIT_WINDOW_TARGET_FROM_PICK.store(
        crate::portrait_lookat::PORTRAIT_WINDOW_TARGET_PICK_NO,
        Ordering::SeqCst,
    );
    crate::portrait_lookat::PORTRAIT_WINDOW_TARGET_SOURCE.store(0, Ordering::SeqCst);
    PORTRAIT_TARGET_NAME_HASH.store(0, Ordering::SeqCst);
    if let Ok(mut g) = PORTRAIT_MOTION_PREV_PLANES.lock() {
        *g = None;
    }
    if let Ok(mut g) = LAST_DEPTH_MASK.lock() {
        *g = None;
    }
    LAST_DEPTH_MASK_INCARNATION.store(0, Ordering::SeqCst);
    // `drive` counts only the pose drive, which sits behind `off_resources_ready`; read it with
    // `render_drive` and `pose_blocked` to tell a frozen head from a pose drive never allowed to run.
    let drive = PROFILE_DRIVE_FRAMES_WINDOW.swap(0, Ordering::SeqCst);
    let display = PROFILE_DISPLAY_FRAMES_WINDOW.swap(0, Ordering::SeqCst);
    let copies = PROFILE_RT_SRV_COPIES_WINDOW.swap(0, Ordering::SeqCst);
    // The session total tells "the copy never succeeds" from "it succeeds outside these windows";
    // the mid-window fast-fail in `lookat_bone_hooks` waits on that answer.
    let copies_total = er_telemetry_core::counters::PROFILE_RT_SRV_COPIES.load(Ordering::SeqCst);
    PROFILE_DRIVE_FRAMES_WINDOW_LAST.store(drive, Ordering::SeqCst);
    PROFILE_DISPLAY_FRAMES_WINDOW_LAST.store(display, Ordering::SeqCst);
    // Per-window deltas of each publish/skip class, so a starved window names its own cause;
    // pin_moves counts content-RT recreations inside the window.
    let winof = |cum: &AtomicUsize, last: &AtomicUsize| -> usize {
        let c = cum.load(Ordering::SeqCst);
        c.saturating_sub(last.swap(c, Ordering::SeqCst))
    };
    // The tick that owns the copy, readback and publish attempt: "did the pipeline run at all".
    let render_drive = winof(
        &er_telemetry_core::counters::PROFILE_RENDER_DRIVE_HITS,
        &er_telemetry_core::counters::PROFILE_RENDER_DRIVE_HITS_WINDOW_MARK,
    );
    // Frames the pose drive skipped for a null native GX resource wrapper.
    let pose_blocked = winof(
        &er_telemetry_core::counters::PORTRAIT_PUMP_BLOCK_OFF_RESOURCE,
        &er_telemetry_core::counters::PORTRAIT_PUMP_BLOCK_OFF_RESOURCE_WINDOW_MARK,
    );
    let published = winof(&PROFILE_PUBLISH_CLEAN, &PROFILE_PUBLISH_CLEAN_WINDOW_MARK);
    let torn = winof(
        &PROFILE_PUBLISH_SKIPPED_TORN,
        &PROFILE_PUBLISH_SKIPPED_TORN_WINDOW_MARK,
    );
    let unkeyed = winof(
        &PROFILE_PUBLISH_SKIPPED_UNKEYED,
        &PROFILE_PUBLISH_SKIPPED_UNKEYED_WINDOW_MARK,
    );
    let multi = winof(
        &PROFILE_MULTI_MODEL_PUBLISH_SKIPS,
        &PROFILE_MULTI_MODEL_PUBLISH_SKIPS_WINDOW_MARK,
    );
    let pin_moves = winof(
        &PROFILE_RT_PIN_SWITCHES,
        &PROFILE_RT_PIN_SWITCHES_WINDOW_MARK,
    );
    let fence_skips = winof(
        &PROFILE_DRIVE_FENCE_SKIPS,
        &PROFILE_DRIVE_FENCE_SKIPS_WINDOW_MARK,
    );
    // Provenance: cb/cs = color from the scene bundle vs the scan; dc/db = depth from the chain vs
    // the BFS; unpaired = frames held for lacking bundle provenance. A starved window with cs/db
    // dominant points at a chain miss.
    let cb = winof(
        &PROFILE_COLOR_FROM_BUNDLE,
        &PROFILE_COLOR_FROM_BUNDLE_WINDOW_MARK,
    );
    let cs = winof(
        &PROFILE_COLOR_FROM_SCAN,
        &PROFILE_COLOR_FROM_SCAN_WINDOW_MARK,
    );
    let dc = winof(
        &PROFILE_DEPTH_FROM_CHAIN,
        &PROFILE_DEPTH_FROM_CHAIN_WINDOW_MARK,
    );
    let db = winof(&PROFILE_DEPTH_FROM_BFS, &PROFILE_DEPTH_FROM_BFS_WINDOW_MARK);
    let unpaired = winof(
        &PROFILE_PUBLISH_SKIPPED_UNPAIRED,
        &PROFILE_PUBLISH_SKIPPED_UNPAIRED_WINDOW_MARK,
    );
    let lowmask = winof(
        &PROFILE_PUBLISH_SKIPPED_LOWMASK,
        &PROFILE_PUBLISH_SKIPPED_LOWMASK_WINDOW_MARK,
    );
    // Display-frame index of this window's first publish ('-' = never published).
    let first_keyed = PROFILE_WINDOW_FIRST_KEYED_DISPLAY.swap(usize::MAX, Ordering::SeqCst);
    PROFILE_WINDOW_FIRST_KEYED_DISPLAY_LAST.store(
        if first_keyed == usize::MAX {
            0
        } else {
            first_keyed
        },
        Ordering::SeqCst,
    );
    let first_keyed_s = if first_keyed == usize::MAX {
        "-".to_owned()
    } else {
        first_keyed.to_string()
    };
    // Evidence for PORTRAIT_MIN_TRANSPARENT_PCT: min transparent share among passing frames vs max
    // among lowmask-held ones ('-' = none in that class).
    let share_min = PROFILE_PUBLISH_SHARE_MIN.swap(usize::MAX, Ordering::SeqCst);
    let share_min_s = if share_min == usize::MAX {
        "-".to_owned()
    } else {
        share_min.to_string()
    };
    let held_max = PROFILE_LOWMASK_SHARE_MAX.swap(0, Ordering::SeqCst);
    let checker = winof(
        &PROFILE_READBACK_CHECKER,
        &PROFILE_READBACK_CHECKER_WINDOW_MARK,
    );
    let badiou = winof(
        &PROFILE_PUBLISH_SKIPPED_BADIOU,
        &PROFILE_PUBLISH_SKIPPED_BADIOU_WINDOW_MARK,
    );
    // A window whose pipeline ran but published no clean portrait is a broken feature for that
    // character: record the dominant cause and count it, unless the mid-window fast-fail already
    // did. Anchored on `render_drive`, not `drive` (which `off_resources_ready` can hold at 0 for a
    // whole run). Evaluated once at close, so it cannot trip on frame 1 of a healthy window.
    if published == 0 && render_drive > 0 {
        let cause = if torn >= unkeyed && torn >= badiou && torn >= lowmask && torn > 0 {
            1 // torn: usable frames the tear metric rejected
        } else if unkeyed >= badiou && unkeyed >= lowmask && unkeyed > 0 {
            2 // unkeyed: depth mask never cut background (opaque/black RT)
        } else if badiou >= lowmask && badiou > 0 {
            3
        } else if lowmask > 0 {
            4
        } else if checker > 0 {
            5
        } else if multi > 0 {
            6
        } else if unpaired > 0 {
            7
        } else if copies == 0 {
            8
        } else if cb + cs + dc + db == 0 {
            9
        } else {
            0
        };
        PORTRAIT_WINDOW_PUBLISH_FAIL_CAUSE.store(cause, Ordering::SeqCst);
        let already = PORTRAIT_WINDOW_PUBLISH_FAIL_LATCHED.load(Ordering::SeqCst) != 0;
        let n = if already {
            PORTRAIT_WINDOW_PUBLISH_FAILURES.load(Ordering::SeqCst)
        } else {
            PORTRAIT_WINDOW_PUBLISH_FAILURES.fetch_add(1, Ordering::SeqCst) + 1
        };
        append_autoload_debug(format_args!(
            "present-overlay: PORTRAIT PUBLISH FAILURE #{n}{} -- window ran {render_drive} render-drive ticks (pose_drive={drive} pose_blocked={pose_blocked}) but published 0 (dominant cause={} torn={torn} unkeyed={unkeyed} badiou={badiou} lowmask={lowmask} checker={checker} multi={multi} unpaired={unpaired} copies={copies} cb={cb} cs={cs} dc={dc} db={db}); HARNESS MUST FAIL until the root render is fixed",
            if already {
                " (already fast-failed)"
            } else {
                ""
            },
            match cause {
                1 => "torn",
                2 => "unkeyed",
                3 => "badiou",
                4 => "lowmask",
                5 => "checker",
                6 => "multi",
                7 => "unpaired",
                8 => "no-copy",
                9 => "no-provenance",
                _ => "unknown",
            }
        ));
    }
    PROFILE_PUBLISH_CLEAN_WINDOW.store(0, Ordering::SeqCst);
    PORTRAIT_WINDOW_PUBLISH_FAIL_LATCHED.store(0, Ordering::SeqCst);
    PORTRAIT_LAST_SKIP_CLASS.store(0, Ordering::SeqCst);
    // Verdicts derived from this window's data, never printed as fixed legends.
    let anim_verdict = if display == 0 {
        "not-displayed"
    } else if pose_blocked > 0 && drive == 0 {
        "pose-drive-blocked"
    } else if drive == 0 {
        "pose-drive-idle"
    } else if drive * 4 < display {
        "FROZE-EARLY"
    } else {
        "animated"
    };
    let publish_verdict = if published > 0 {
        "ok"
    } else if render_drive > 0 {
        "PUBLISH-FAILURE (see the failure line above; the dominant skip class is the cause)"
    } else {
        "no-render-drive"
    };
    // `frozen_before_cover_stop_ms`: from the last publish to the cover release; 0 means the head
    // was still moving when the screen came down. `last_draw_tick_ms` tells a tick that stopped
    // running from one that ran with nothing new to publish.
    let last_publish = er_telemetry_core::counters::PORTRAIT_LAST_PUBLISH_MS.load(Ordering::SeqCst);
    let last_tick = er_telemetry_core::counters::PORTRAIT_LAST_DRAW_TICK_MS.load(Ordering::SeqCst);
    let cover_stop = er_telemetry_core::counters::BOOT_VIEW_STOP_MS.load(Ordering::SeqCst);
    let frozen_ms = if last_publish == 0 || cover_stop == 0 {
        // Not measurable; 0 would read as a clean result.
        usize::MAX
    } else {
        cover_stop.saturating_sub(last_publish)
    };
    append_autoload_debug(format_args!(
        "present-overlay: loading-portrait window reset ({reason}{}) -- displayed {display} frames / pose_drive {drive} (blocked={pose_blocked}) / render_drive {render_drive}; anim={anim_verdict} publish={publish_verdict}; live[last_publish_ms={last_publish} last_draw_tick_ms={last_tick} cover_stop_ms={cover_stop} frozen_before_cover_stop_ms={frozen_ms}]; publish[clean={published} torn={torn} unkeyed={unkeyed} lowmask={lowmask} badiou={badiou} checker={checker} multi={multi} pin_moves={pin_moves} fence_skips={fence_skips} unpaired={unpaired} copies={copies} copies_total={copies_total} first_keyed={first_keyed_s}] share[pass_min={share_min_s} held_max={held_max}] src[color bundle={cb}/scan={cs} depth chain={dc}/bfs={db}]; pins/spare cleared for the next load",
        if hold_bridge {
            ", same-identity bridge HELD"
        } else {
            ""
        }
    ));
}

/// Drop the cached depth mask and depth pin so the next `apply_depth_alpha_key` recomputes the
/// silhouette from the new model's depth, never cutting the previous character's shape out of it.
/// The gap fails open (an opaque head).
pub fn invalidate_portrait_depth_mask() {
    PROFILE_DEPTH_PIN.store(0, Ordering::SeqCst);
    if let Ok(mut g) = LAST_DEPTH_MASK.lock() {
        *g = None;
    }
    LAST_DEPTH_MASK_INCARNATION.store(0, Ordering::SeqCst);
}

/// True if the read-back RGBA8 image has any non-black texel (`max(R,G,B) > 24`) inside a center
/// 64x64 region. Used to set `LOADING_BG_PORTRAIT_NONBLACK` -- a quick "did we capture a real head
/// vs a blank/black offscreen" oracle.
pub fn portrait_center_nonblack(width: u32, height: u32, pixels: &[u8]) -> bool {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * RGBA8_BPP {
        return false;
    }
    const REGION: usize = 64;
    let half = REGION / 2;
    let cx = w / 2;
    let cy = h / 2;
    let x0 = cx.saturating_sub(half);
    let x1 = (cx + half).min(w);
    let y0 = cy.saturating_sub(half);
    let y1 = (cy + half).min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = (y * w + x) * RGBA8_BPP;
            let r = pixels[idx];
            let g = pixels[idx + 1];
            let b = pixels[idx + 2];
            if r.max(g).max(b) > 24 {
                return true;
            }
        }
    }
    false
}

/// True if the read-back RGBA8 image looks like a solid-color checker placeholder (our er-tpf
/// magenta/white or magenta/yellow cover, or an RT clear pattern) rather than a rendered head, which
/// `portrait_center_nonblack` cannot tell apart. Over the center region, quantized to 5 bits per
/// channel: a checker if the 2 most common colors cover >= 85% of samples and >= 70% are "pure"
/// (every channel < 16 or > 239).
pub fn portrait_looks_like_checker(width: u32, height: u32, pixels: &[u8]) -> bool {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * RGBA8_BPP {
        return false;
    }
    const REGION: usize = 128;
    let half = REGION / 2;
    let (cx, cy) = (w / 2, h / 2);
    let x0 = cx.saturating_sub(half);
    let x1 = (cx + half).min(w);
    let y0 = cy.saturating_sub(half);
    let y1 = (cy + half).min(h);
    let mut counts: std::collections::HashMap<u16, u32> = std::collections::HashMap::new();
    let mut total = 0u32;
    let mut pure = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = (y * w + x) * RGBA8_BPP;
            let (r, g, b) = (pixels[idx], pixels[idx + 1], pixels[idx + 2]);
            let is_pure = |c: u8| !(16..=239).contains(&c);
            if is_pure(r) && is_pure(g) && is_pure(b) {
                pure += 1;
            }
            let key = (((r >> 3) as u16) << 10) | (((g >> 3) as u16) << 5) | ((b >> 3) as u16);
            *counts.entry(key).or_insert(0) += 1;
            total += 1;
        }
    }
    if total == 0 {
        return false;
    }
    let mut vals: Vec<u32> = counts.values().copied().collect();
    vals.sort_unstable_by(|a, b| b.cmp(a));
    let top2: u32 = vals.iter().take(2).sum();
    let top2_frac = top2 as f32 / total as f32;
    let pure_frac = pure as f32 / total as f32;
    top2_frac >= 0.85 && pure_frac >= 0.70
}
