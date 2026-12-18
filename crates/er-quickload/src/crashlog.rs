//! Crash and exit logging: the vectored handler, exit-path hooks, unhandled-exception filter,
//! debug watchpoints and software breakpoints.

#[allow(unused_imports)]
use std::{
    ffi::c_void,
    fs,
    path::PathBuf,
    sync::OnceLock,
    sync::atomic::{AtomicUsize, Ordering},
};

#[allow(unused_imports)]
use crate::mh::{MH_Initialize, MH_STATUS};
#[allow(unused_imports)]
use er_crash_logging_core::latest_record::{identity, says_fatal_this_run};
#[allow(unused_imports)]
use fromsoftware_shared::Program;
#[allow(unused_imports)]
use pelite::pe64::Pe;
#[allow(unused_imports)]
use windows::Win32::System::Threading::GetCurrentProcessId;

// The loader walk behind `modbt=[...]` and its address lookup, shared with er-crash-logging-core.
#[allow(unused_imports)]
use er_game_base::mem::{loaded_modules, module_for_addr};

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{ffi::*, hooks::*, telemetry::*};

mod module_resolution;
mod veh_exit_hooks;

#[allow(unused_imports)]
pub(crate) use self::{module_resolution::*, veh_exit_hooks::*};
