//! The boot Continue load: native Continue drive (`product_continue`) and the native full-save-read
//! chain and slot resolution (`slot_resolution`).

use super::*;

// Also re-exported by `crate::constants`, which can leave these reading as unused.
#[allow(unused_imports)]
pub(crate) use er_profile_summary_core::picked_refresh::{
    direct_source_slot_summary_real, refresh_boot_default_profile_summary,
    refresh_direct_source_profile_summary,
};

mod product_continue;
pub(crate) use product_continue::*;

mod slot_resolution;
pub(crate) use slot_resolution::*;
