//! The d180 leaf-tick counter, bumped by `cap_menu_item_update_hook` and read in
//! `experiments/trace/menu_constructor_capture.rs`. The root re-exports every name through its
//! `constants.rs` glob.

use crate::prelude::*;

/// Count of genuine d180 leaf-Update ticks (bumped only by `cap_menu_item_update_hook` when the
/// ticked item classifies to dialog_factory). Distinct from `MENU_LOAD_GAME_ITEM`, which the static
/// sequence-iter walk can also set without d180 actually ticking.
pub static MENU_D180_LEAF_TICKED: AtomicUsize = AtomicUsize::new(MENU_TRACE_UNSEEN_SEQ);
