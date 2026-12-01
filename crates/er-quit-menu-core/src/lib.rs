//! The customized post-autoload vanilla System>Quit menu: the row cloner and router
//! (`row_cloner`, `rows`), the Save Game row and its flow (`save_game_row`, `save_flow`,
//! `save_flow_boxes`, `save_dest_*`), the in-game `05_010_ProfileSelect` save picker
//! (`save_picker_menu`), the OS-dialog entry points and their dim cover (`os_dialog`, `dim`), and
//! the build-link rows.
//!
//! # Boundary this crate does not cross: save suppression
//!
//! "The Save Game menu row and the flow it drives" is this crate. "Save suppression and
//! save-redirect internals" is not: that is `er-save-suppress` (with its own standalone
//! `er-save-disable`) and the product. This crate only asks, through the seam, for the one-shot
//! bypass that makes the Save Game row the single path that really writes.
//!
//! Product state crosses the seam as injected function pointers: see
//! [`host::install_host`]. This crate must not depend on the root crate.

pub mod host;
pub use host::*;

// Deliberately outside the `#[cfg(windows)]` modules below: a pure serve-or-not decision about the
// `05_010_ProfileSelect` chrome, whose tests run on the host.
pub mod profile_select_chrome_gate;
// The ilhook mid hook inside the profile-renderer refresh. Outside the `#[cfg(windows)]` modules so
// its routine's tests run on the host; the installer itself is game-target only.
pub mod profile_table_mid_hook;
// The save decode that lets a product-less shell fill the rows the chrome makes room for, so the
// gate above answers yes instead of turning the styling off.
pub mod standalone_character_rows;

pub mod profile_rows;
pub mod prologues;
#[cfg(windows)]
pub mod quit_dialog_layout;
#[cfg(windows)]
pub mod row_identity;
pub mod row_text;
pub mod rows;
// Host-buildable on purpose: a shell's row set comes from a file a player edits, and the parse is
// the half worth proving on a machine with no game in it.
pub mod row_config;
// The Save Game row's flow, its message boxes, its destination identity/commit, and the row
// itself. Every one of them detours the game or reads its RAM (`er_game_base`, `er_hook`,
// `er_title_flow`, the `save_dest_commit_runtime` sibling), so they build on the game target
// only.
#[cfg(windows)]
pub mod save_dest_commit;
#[cfg(windows)]
pub mod save_dest_identity;
#[cfg(windows)]
pub mod save_flow;
#[cfg(windows)]
pub mod save_flow_boxes;
#[cfg(windows)]
pub mod save_game_row;

#[cfg(windows)]
pub mod arm;
pub mod build_url_backdrop;
#[cfg(windows)]
pub mod build_url_clipboard;
#[cfg(windows)]
pub mod build_url_editor;
#[cfg(windows)]
pub mod build_url_row;
#[cfg(windows)]
pub mod dim;
#[cfg(windows)]
pub mod game_task;
#[cfg(windows)]
pub mod generate_build_link_row;
#[cfg(windows)]
pub mod gfx_swap;
#[cfg(windows)]
pub mod menu_pump;
pub mod msg_text_ids;
#[cfg(windows)]
pub mod profile_load_dialog;
/// Which fields of a `05_010_ProfileSelect` row are on screen, and whether the row is one of ours.
#[cfg(windows)]
pub mod profile_row_chrome;
// Reads the live `CSScaleformLoadInfo` through `er_game_base::mem` and detours the
// MenuWindowJob constructor: game target only.
#[cfg(windows)]
pub mod profile_select_movie_key;
#[cfg(windows)]
pub mod profile_table_guard;
#[cfg(windows)]
pub mod row_cloner;
// Registers rows against `er_title_flow`'s menu-surface constants: game target only.
#[cfg(windows)]
pub mod row_registry;
/// The snapshot that restores the game's records after the picker borrows them for browse rows.
#[cfg(windows)]
pub mod row_staging;
#[cfg(windows)]
pub mod save_dest_commit_runtime;
/// The `CreateFileW` detour a destination commit's redirect window is read through.
#[cfg(windows)]
pub mod save_dest_open_redirect;
/// The picker's arrow keys, read out of the DirectInput buffer the game itself reads.
#[cfg(windows)]
pub mod save_picker_dinput_nav;
#[cfg(windows)]
pub mod save_picker_menu;
/// Directional menu input read from the game's own `CS::MoveDir` resolver.
#[cfg(windows)]
pub mod save_picker_native_nav;
/// The native `05_010` list's own input and geometry, rebased for a sliding ten-row window.
#[cfg(windows)]
pub mod save_picker_native_scroll_input;
/// Which device a picker direction came from. Outside the `cfg(windows)` half so it is tested.
pub mod save_picker_nav_ownership;
/// The Scaleform-HTML string shapes a ProfileSelect row's text is written in.
pub mod scaleform_html;
#[cfg(windows)]
pub mod scaleform_proxy;
#[cfg(windows)]
pub mod software_keyboard;
/// The `02_000_IngameTop` / `02_040_OptionSetting` hide and restore a ProfileSelect overlay needs.
#[cfg(windows)]
pub mod system_windows;
#[cfg(windows)]
pub use dim::*;
#[cfg(windows)]
pub mod os_dialog;
#[cfg(windows)]
pub use os_dialog::*;

pub use rows::*;
// The three modules these re-export are `#[cfg(windows)]` above, so their glob is too.
#[cfg(windows)]
pub use save_dest_commit::*;
#[cfg(windows)]
pub use save_dest_identity::*;
#[cfg(windows)]
pub use save_flow_boxes::*;
