//! Fault-safe memory readers and game-address helpers, re-exported from `er-game-base`.

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, ffi::*, hooks::*, telemetry::*};

pub(crate) use er_game_base::mem::{
    game_module_base, game_rva, game_rva_for_hook, is_heap_aligned_ptr, safe_read_f32,
    safe_read_i32, safe_read_u8, safe_read_u16, safe_read_usize, vtable_in_game_image,
};

pub(crate) use er_game_base::pgd::{
    read_utf16_name_units, utf16_name_empty_like, utf16_names_equal,
};

/// `base + rva` for a 2.7.2.0 rva when the running build is 2.7.2.0, or `None` on any other build.
///
/// Every direct call goes through here: an `er-hook` detour refuses a foreign-build target, but a
/// hand-built function pointer on another build jumps into the middle of unrelated code.
#[cfg(windows)]
pub(crate) fn gated_game_fn(rva: usize, what: &'static str) -> Option<usize> {
    er_game_base::mem::game_rva_named(rva as u32, what).ok()
}
