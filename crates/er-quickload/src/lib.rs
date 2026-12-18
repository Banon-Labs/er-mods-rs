#[cfg(not(windows))]
pub fn host_diagnostic_stub() {}

// Deliberately outside the `#[cfg(windows)]` block below, like `menu_window_run_gate`: pure
// predicates whose tests run on the host (`cargo test -p er-quickload --lib`).
pub mod profile_select_chrome_gate;

// Deliberately outside the `#[cfg(windows)]` block below.
pub mod orphan_title_window;

// Deliberately outside the `#[cfg(windows)]` block below.
pub mod autoload_cover_gates;

#[cfg(windows)]
use std::{
    ffi::c_void,
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};

#[cfg(windows)]
use eldenring::{
    cs::{CSTaskGroupIndex, CSTaskImp, GameMan, PlayerIns},
    fd4::FD4TaskData,
};
#[cfg(windows)]
use er_save_loader::{GameManTelemetry, SaveLoadContext, SaveLoader};
#[cfg(windows)]
use fromsoftware_shared::{FromStatic, InstanceError, SharedTaskImpExt};
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::HINSTANCE,
        System::{
            LibraryLoader::{GetModuleHandleA, GetProcAddress, LoadLibraryA},
            SystemServices::DLL_PROCESS_ATTACH,
            Threading::GetCurrentProcessId,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    },
    core::PCSTR,
};

#[cfg(windows)]
mod config;
#[cfg(windows)]
mod constants;
#[cfg(windows)]
mod crashlog;
#[cfg(windows)]
mod ffi;
#[cfg(windows)]
mod hooks;
#[cfg(windows)]
mod input_blocker;
// Deliberately outside `#[cfg(windows)]`: a pure predicate, host-tested.
pub mod menu_window_run_gate;
#[cfg(windows)]
mod mh;
#[cfg(windows)]
mod telemetry;

#[cfg(windows)]
mod save_redirect;
#[cfg(windows)]
pub(crate) use save_redirect::*;

// Diagnostics, behind the `menu-trace` feature.
#[cfg(all(windows, feature = "menu-trace"))]
mod trace;
#[cfg(all(windows, feature = "menu-trace"))]
pub(crate) use trace::*;

#[cfg(windows)]
mod startup_hooks;
#[cfg(windows)]
pub(crate) use startup_hooks::*;

#[cfg(windows)]
mod gpu_readback;
#[cfg(windows)]
pub(crate) use gpu_readback::*;

#[cfg(windows)]
mod present_overlay;
#[cfg(windows)]
pub(crate) use present_overlay::*;

#[cfg(windows)]
mod gpu_frame_timing;
#[cfg(windows)]
pub(crate) use gpu_frame_timing::*;

// native_overlay lives in er-loading-portrait-core; the rest of that crate's surface comes in
// through the glob shims in gpu_readback.rs / startup_hooks.rs.
#[cfg(windows)]
pub(crate) use er_loading_portrait_core::{NATIVE_OVERLAY_SHOW, install_native_overlay};

#[cfg(windows)]
pub(crate) mod can_move_probe;
#[cfg(windows)]
pub(crate) mod input_block;
#[cfg(windows)]
pub(crate) use input_block::*;

#[cfg(windows)]
mod input_trace;
#[cfg(windows)]
pub(crate) use input_trace::*;

#[cfg(windows)]
mod own_load;
#[cfg(windows)]
pub(crate) use own_load::*;

#[cfg(windows)]
mod menu_diag;
#[cfg(windows)]
pub(crate) use menu_diag::*;

#[cfg(windows)]
mod mem;
#[cfg(windows)]
pub(crate) use mem::*;

#[cfg(windows)]
mod gating;
#[cfg(windows)]
pub(crate) use gating::*;

#[cfg(windows)]
mod own_stepper;
#[cfg(windows)]
pub(crate) use own_stepper::*;

#[cfg(windows)]
mod continue_load;
#[cfg(windows)]
pub(crate) use continue_load::*;

#[cfg(windows)]
mod save_picker;

#[cfg(windows)]
mod lifecycle;
#[cfg(windows)]
pub(crate) use lifecycle::*;

#[cfg(windows)]
mod product_core_own_stepper;
#[cfg(windows)]
pub(crate) use product_core_own_stepper::*;

// The crate root's view of these modules, which every `use crate::*` in the crate sees.
#[cfg(windows)]
#[allow(unused_imports)]
use crate::{config::*, constants::*, crashlog::*, ffi::*, hooks::*, telemetry::*};

// An inline module rather than `src/lib_parts.rs`: the files under `lib_parts/` are the DLL entry
// and its helpers, which the crate-extraction ledger does not count.
#[cfg(windows)]
mod lib_parts {
    pub(crate) mod dll_entry_parts;
    pub(crate) mod runtime_helpers;

    #[allow(unused_imports)]
    pub(crate) use self::{dll_entry_parts::*, runtime_helpers::*};
}
#[cfg(windows)]
#[allow(unused_imports)]
pub(crate) use lib_parts::*;
