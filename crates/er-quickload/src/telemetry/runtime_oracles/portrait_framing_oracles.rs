#[allow(unused_imports)]
use super::*;

// Portrait framing oracles: the frozen crop envelope and the applied orbit camera, which together
// decide the portrait's apparent size, so two characters' framing can be compared.

pub(super) fn write_portrait_framing_oracles(body: &mut String) {
    // Crop envelope (portrait_overlay.rs): the head's alpha bounding box, unioned over the first
    // PORTRAIT_CROP_SEED_N frames and then frozen, then rescaled to 80% of screen height (apparent
    // head size is `dst_h / crop_h`). minx/miny start at `usize::MAX` and maxx/maxy at 0, so a run
    // that never seeded reports that sentinel pair. `seed_frames` saturates at PORTRAIT_CROP_SEED_N,
    // after which the rect is fixed for the loading screen. `growth_events` = folds that moved a
    // bound (per-event detail: `portrait-crop[sN/40]` lines in the autoload debug log). A rect
    // covering (nearly) the whole source means an opaque, unkeyed frame was folded in.
    push_json_usize(
        body,
        "oracle_portrait_crop_minx",
        PORTRAIT_CROP_MINX.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_crop_miny",
        PORTRAIT_CROP_MINY.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_crop_maxx",
        PORTRAIT_CROP_MAXX.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_crop_maxy",
        PORTRAIT_CROP_MAXY.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_crop_seed_frames",
        PORTRAIT_CROP_SEED_FRAMES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_crop_growth_events",
        PORTRAIT_CROP_GROWTH_EVENTS.load(Ordering::SeqCst),
    );
    // Applied orbit camera (lookat_stage_camera.rs `apply_profile_camera_override`): the seven values
    // the last successful apply wrote into the renderer (statically, `MenuOffscrRendParam` row 20
    // serves all ten slots).
    //
    // These are the applied values, i.e. the engine baseline after PROFILE_CAM_DISTANCE_SCALE /
    // _PITCH_DELTA_RAD / _YAW_DELTA_RAD / _FOV_SCALE, because that is what the render actually used;
    // the untransformed baseline goes to the autoload debug log at its latch site. Angles are radians.
    // All-zero means no apply has succeeded yet, which `oracle_profile_cam_apply_calls == 0` also says.
    let cam = |counter: &std::sync::atomic::AtomicUsize| -> f32 {
        f32::from_bits(counter.load(Ordering::SeqCst) as u32)
    };
    body.push_str(&format!(
        "  \"oracle_profile_cam_last_target_x\": {:.4},\n  \"oracle_profile_cam_last_target_y\": {:.4},\n  \"oracle_profile_cam_last_target_z\": {:.4},\n  \"oracle_profile_cam_last_distance\": {:.4},\n  \"oracle_profile_cam_last_pitch\": {:.4},\n  \"oracle_profile_cam_last_yaw\": {:.4},\n  \"oracle_profile_cam_last_fov\": {:.4},\n",
        cam(&PROFILE_CAM_LAST_TARGET_X_BITS),
        cam(&PROFILE_CAM_LAST_TARGET_Y_BITS),
        cam(&PROFILE_CAM_LAST_TARGET_Z_BITS),
        cam(&PROFILE_CAM_LAST_DISTANCE_BITS),
        cam(&PROFILE_CAM_LAST_PITCH_BITS),
        cam(&PROFILE_CAM_LAST_YAW_BITS),
        cam(&PROFILE_CAM_LAST_FOV_BITS),
    ));
    // Unmasked-frame refusals (mask gate).
    //
    // `draw_refused_unmasked` counts frames the compositor declined to blit because the published
    // buffer had no alpha cut (`portrait_onto`, er-loading-portrait-core). `bake_publish_refused_unmasked`
    // counts the same refusal one stage earlier, at the two colour-only readback writers that can put
    // an opaque buffer into LOADING_BG_PORTRAIT_RGBA in the first place (`save_swap_profile_table.rs`
    // and the default-off diagnostic in `dlstring_lookat_math.rs`).
    //
    // How to read the pair against `oracle_portrait_onto_draw_hits` and the crop bounds above:
    //   * bake > 0, draw == 0 -- the capture side produced an unmasked frame and the publish gate ate
    //     it. Expected on the live path: the bake fires at FrameBegin before the depth-keyed worker has
    //     a frame to publish. The head appears when the worker publishes; nothing wrong.
    //   * draw > 0 -- an unmasked buffer got past publish and only the compositor stopped it. That is a
    //     publish-side hole, not a compositor one; find the writer.
    //   * both 0 with `oracle_portrait_alpha_cover_pct` near 100 -- the gate is not catching what it was
    //     built for.
    push_json_usize(
        body,
        "oracle_portrait_draw_refused_unmasked",
        PORTRAIT_DRAW_REFUSED_UNMASKED.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_bake_publish_refused_unmasked",
        PORTRAIT_BAKE_PUBLISH_REFUSED_UNMASKED.load(Ordering::SeqCst),
    );
}
