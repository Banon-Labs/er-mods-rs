// Runtime telemetry and in-process oracle writers. The submodules share the `telemetry` namespace
// through `use super::*`, and their items are re-exported into it below.

#[allow(unused_imports)]
use super::*;

mod bootstrap;
mod game_man_snapshot;
mod oracles_character_identity;
mod oracles_engine_loop;
mod oracles_loading_cover;
mod oracles_loading_screen_live;
mod oracles_portrait_pipeline;
mod oracles_render_state;
mod oracles_title_visuals;
mod portrait_bridge_hold_oracles;
mod portrait_framing_oracles;
mod write_game_module_oracles;
mod write_oracle;
mod write_telemetry;
mod write_title_load_route_oracles;

#[allow(unused_imports)]
pub(crate) use self::{
    bootstrap::*, game_man_snapshot::*, oracles_character_identity::*, oracles_engine_loop::*,
    oracles_loading_cover::*, oracles_loading_screen_live::*, oracles_portrait_pipeline::*,
    oracles_render_state::*, oracles_title_visuals::*, portrait_bridge_hold_oracles::*,
    portrait_framing_oracles::*, write_game_module_oracles::*, write_oracle::*, write_telemetry::*,
    write_title_load_route_oracles::*,
};
