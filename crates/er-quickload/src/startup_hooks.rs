//! Startup-hook glue for product loading flows, save-picker/quit-menu features, and
//! runtime diagnostics. The `pub(crate) use` re-exports keep the older flat names resolving.
//!
//! Ownership groups:
//! * `loading_cover/` -- title/loading-cover/product boot resources that stay with the
//!   product until the loading-cover extraction resumes.
//! * `save_picker/` -- product (A), the boot missing-save picker and its shared OS dialog
//!   mechanism.
//! * `quit_menu/` -- product (B), the customized System>Quit menu, Load Profile rows,
//!   Save Game flow, destination picker, dim cover, and ownership fixes.
//! * `diagnostics/` -- agent/runtime-probe traces and diagnostics that must not be
//!   dragged into standalone feature crates.
//!
//! The loading-screen portrait capture pipeline and stats producer are in
//! `er-loading-portrait-core`.

pub(crate) use er_loading_portrait_core::*;

pub(crate) use er_telemetry_core::counters::BOOT_SAVE_CONTAINER_MATCHES_RUNTIME;
pub(crate) use er_telemetry_core::counters::CORRUPTED_SAVE_SEEN_COUNT;
#[cfg(feature = "quit-rows")]
pub(crate) use er_telemetry_core::counters::MSGBOX_BUILDS_AT_SWITCH_ARM;
pub(crate) use er_telemetry_core::counters::NETWORK_CHECK_SHORTCIRCUIT_COUNT;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_BAD_FRAMES;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_BAD_FRAMES_TOTAL;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_BAD_MASK;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_CAPTURE_EFFECTIVE_ID;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_CAPTURE_VERDICT;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_FIRST_EFFECTIVE_ID;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_FIRST_UNK0;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_FIRST_UNKD4;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_FIRST_UNKD8;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_ORACLE_SLOT;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_ORACLE_WINDOW;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_RECORD_PARAM_ID;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_SAMPLED_FRAMES;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_WINDOWS_BAD;
pub(crate) use er_telemetry_core::counters::PORTRAIT_EQUIP_WINDOWS_SAMPLED;
pub(crate) use er_telemetry_core::counters::PORTRAIT_FACE_IDENTITY_CHECKS;
pub(crate) use er_telemetry_core::counters::PORTRAIT_FACE_IDENTITY_MISMATCHES;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_CANCEL_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_COMMIT_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_COMMIT_FAIL;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_LIVE_BAK_MUTATED;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_LIVE_FILE_MUTATED;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_LIVE_OVERWRITE_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_PICKER_OPEN_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_REDIRECT_ARMED;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_REDIRECT_HITS;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_SEED_FAIL_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_SEEDED_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_TARGET_EXISTING_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_TARGET_NEW_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_TARGET_STRUCTURE_OK;
pub(crate) use er_telemetry_core::counters::SAVE_DEST_TARGET_WRITTEN_OK;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_CANCEL_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_MODE_ACTIVE;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OPEN_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_PICK_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_PICK_REJECT_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_REPOPULATE_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_RESUBMIT_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_STAGED_ROW_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_SURFACE;
pub(crate) use er_telemetry_core::counters::TESTNET_FF_FIRED_EPOCH;
pub(crate) use er_telemetry_core::counters::TITLE_OPEN_MENU_PASSTHROUGH_AFTER_SUPPRESS_COUNT;
pub(crate) use er_telemetry_core::counters::TITLE_OPEN_MENU_PASSTHROUGH_COUNT;
pub(crate) use er_telemetry_core::counters::TITLE_OPEN_MENU_SUPPRESSED_COUNT;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_CHANGE_DISPLAY_CALLS;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_CREATE_WINDOW_CALLS;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_EARLY_APPLY_MS;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_EARLY_APPLY_RECT;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_EARLY_APPLY_RESULT;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_MOVE_WINDOW_CALLS;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_SET_WINDOW_LONG_CALLS;
pub(crate) use er_telemetry_core::counters::WINRECONFIG_SET_WINDOW_POS_CALLS;
mod loading_cover;
pub(crate) use loading_cover::*;

// The cloned System>Quit rows (Load Character, Load Character from File, Load Build from URL) and
// the switch machine behind them. Without the feature there is no stub: every caller is gated at
// its own site.
#[cfg(feature = "quit-rows")]
mod quit_menu;
#[cfg(feature = "quit-rows")]
pub(crate) use quit_menu::*;

mod save_picker;
pub(crate) use save_picker::*;

mod diagnostics;
pub(crate) use diagnostics::*;
