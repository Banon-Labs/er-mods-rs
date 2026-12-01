//! Attach-time hook installation and the per-frame game-task tick. Hook order here is
//! behavior: keep it.

use super::*;

// The Save Game row's flow lives in `er-quit-menu-core`.
pub(crate) use er_quit_menu_core::save_dest_commit_runtime::*;
pub(crate) use er_quit_menu_core::save_flow::*;
pub(crate) use er_quit_menu_core::save_flow_boxes::*;
pub(crate) use er_quit_menu_core::save_game_row::*;

mod task_tick;
pub(crate) use task_tick::*;

mod title_visual_startup;
pub(crate) use title_visual_startup::*;

mod hook_installers;
pub(crate) use hook_installers::*;
