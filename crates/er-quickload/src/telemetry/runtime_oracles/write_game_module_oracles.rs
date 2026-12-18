#[allow(unused_imports)]
use super::*;

// The game-module oracle emission spine: the order the `oracles_*.rs` subsystems emit in. Keep it
// stable; runs are diffed by field order.

pub(super) fn write_game_module_oracles(body: &mut String) {
    // Outside the `game_module_base` gate: the frame-time counters are ours.
    write_frame_pacing_oracles(body);
    if let Ok(base) = crate::game_module_base() {
        write_engine_loop_oracles(body, base);
        let play_time_live = write_character_identity_oracles(body);
        write_render_state_oracles(body, base);
        let title_custom_cover_profile_source_ready = write_title_visual_oracles(body, base);
        write_loading_cover_oracles(body);
        write_portrait_pipeline_oracles(body, base);
        write_loading_screen_live_oracles(
            body,
            play_time_live,
            title_custom_cover_profile_source_ready,
        );
    }
}
