//! Product re-export facade for `er_quit_menu_core::software_keyboard`: the native
//! `CS::SoftwareKeyboard` job and the two text fields it opens. It reaches the picker and the path
//! editor's caret latch through the `QuitMenuHost` seam, installed in `DllMain`.

#[cfg(feature = "quit-rows")]
pub(crate) use er_quit_menu_core::software_keyboard::*;
