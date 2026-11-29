// Runtime diagnostic detours with no product feature ownership. Log-only traces live in the
// `er-diag-harness` cdylib. `layout_global_hooks` owns real product surface (the System>Quit cloned
// rows, the splash-skip patch, the pre-world Wwise mute) despite living here.
use crate::mh::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};
use crate::*;
use crate::{crashlog::*, ffi::*, telemetry::*};
use eldenring::cs::PlayerIns;
use std::{ffi::c_void, sync::atomic::Ordering};

pub(crate) mod scaleform_handler_hooks;
pub(crate) use scaleform_handler_hooks::*;

pub(crate) mod system_quit_ownership_repro;
pub(crate) use system_quit_ownership_repro::*;

pub(crate) mod layout_global_hooks;
pub(crate) use layout_global_hooks::*;
