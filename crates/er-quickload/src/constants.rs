//! Runtime constants, static state, and reverse-engineered layout facts.

use std::sync::{Once, atomic::AtomicUsize};

use eldenring::{
    cs::{EquipGameData, GameDataMan, GameMan, PlayerGameData},
    dlkr::DLAllocator,
};
use fromsoftware_shared::FromStatic;

pub(crate) const DLL_MAIN_SUCCESS: i32 = 1;
pub(crate) const DIRECTINPUT_FORWARD_UNRESOLVED: usize = 0;
pub(crate) const DIRECTINPUT_FORWARD_ERROR_MOD_NOT_FOUND: i32 = 0x8007_007e_u32 as i32;
pub(crate) const DINPUT8_SYSTEM_DLL: &[u8] = b"C:\\windows\\system32\\dinput8.dll\0";
pub(crate) const DIRECTINPUT8_CREATE_SYMBOL: &[u8] = b"DirectInput8Create\0";
pub(crate) const APPEAR_ANIMATION_ID: i32 = 63010;
/// TimeAct animation IDs at or below this value mark unused/cleared queue
/// slots rather than a real animation.
pub(crate) const INVALID_ANIMATION_ID_FLOOR: i32 = 0;
/// Current local-player TimeAct animation id, or 0 when none/player unavailable. This is the product
/// semaphore for "player animations are going" and is later than bare world/player-present readiness.
pub(crate) use er_telemetry_core::counters::PLAYER_CURRENT_ANIMATION_ID;
pub(crate) const ANIM_QUEUE_SLOT_STEP: u32 = 1;
pub(crate) const ANIM_QUEUE_SCAN_FLOOR: u32 = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const CUSTOM_CALL_DEFAULT_ID: i32 = 0;
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const NEXT_INDEX_OFFSET: usize = 1;
pub(crate) const TITLE_HANDOFF_INCOMPLETE: usize = 0;
pub(crate) const TITLE_HANDOFF_COMPLETE_VALUE: usize = 1;
pub(crate) const STACK_TRACE_FRAME_COUNT: usize = 8;
pub(crate) const STACK_TRACE_FRAMES_TO_SKIP: u32 = 0;
pub(crate) use er_title_flow::HOOK_FALSE_RETURN;
pub(crate) use er_title_flow::HOOK_ORIGINAL_UNSET;
pub(crate) use er_title_flow::NULL_MODULE_BASE;

pub(crate) use er_title_flow::RuntimeGlobalRva;

/// Access-violation NTSTATUS (0xC0000005) as the i32 the OS passes to a VEH.
pub(crate) const EXCEPTION_ACCESS_VIOLATION_CODE: u32 = 0xC000_0005;
/// VEH disposition: leave the exception for the game's own handlers.
pub(crate) const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
/// Run our VEH first so it logs before Arxan's handlers consume the exception.
pub(crate) const VECTORED_FIRST_HANDLER: u32 = 1;
/// Cap access-violation log lines so an Arxan exception storm cannot fill disk; high enough that
/// earlier Arxan first-chance AVs do not exhaust it before a late reload AV.
pub(crate) const MAX_AV_LOG_LINES: usize = 256;
pub(crate) const AV_LOG_LINE_INCREMENT: usize = 1;
/// NTSTATUS severity field (bits 30-31) and its "error" value. The VEH's catch-all arm logs only
/// error-severity exceptions: that admits the whole crash family (stack overflow, fastfail, heap
/// corruption, illegal instruction, C++/Rust throw) while excluding the codes the process raises as
/// routine control flow -- `DBG_PRINTEXCEPTION_C` (0x40010006), the MSVC thread-name exception
/// (0x406D1388, both severity `informational`) and our own #BP/single-step traps (severity
/// `warning`), which earlier arms of the handler own anyway.
pub(crate) const EXCEPTION_SEVERITY_MASK: u32 = 0xC000_0000;
pub(crate) const EXCEPTION_SEVERITY_ERROR: u32 = 0xC000_0000;
/// The exception codes this DLL's own failures arrive as.
pub(crate) const EXCEPTION_STACK_OVERFLOW_CODE: u32 = 0xC000_00FD;
pub(crate) const EXCEPTION_ILLEGAL_INSTRUCTION_CODE: u32 = 0xC000_001D;
pub(crate) const EXCEPTION_HEAP_CORRUPTION_CODE: u32 = 0xC000_0374;
pub(crate) const EXCEPTION_FAIL_FAST_CODE: u32 = 0xC000_0409;
pub(crate) const EXCEPTION_CPP_THROW_CODE: u32 = 0xE06D_7363;
pub(crate) const EXCEPTION_IN_PAGE_ERROR_CODE: u32 = 0xC000_0006;
pub(crate) const EXCEPTION_INT_DIVIDE_BY_ZERO_CODE: u32 = 0xC000_0094;
pub(crate) const EXCEPTION_PRIVILEGED_INSTRUCTION_CODE: u32 = 0xC000_0096;
pub(crate) const EXCEPTION_NONCONTINUABLE_CODE: u32 = 0xC000_0025;
/// Dedicated budget for the process-fatal codes, kept separate from the general one so a C++/Rust
/// throw storm can never spend the budget that has to be there for the single stack-overflow line.
pub(crate) const MAX_FATAL_EXCEPTION_LOG_LINES: usize = 4;
/// Shared budget for every other error-severity code (first-chance C++ throws are frequent).
pub(crate) const MAX_OTHER_EXCEPTION_LOG_LINES: usize = 24;
/// Number of process-exit paths hooked (ExitProcess, TerminateProcess,
/// RtlExitUserProcess, NtTerminateProcess).
pub(crate) const CRASH_EXIT_TARGET_COUNT: usize = 4;
// Hardware write-watchpoint on GameMan+0xc30 (the save-mount map write): set DR0 to
// &c30 + DR7 to a 4-byte data-write breakpoint on the game threads, so the exact
// writing instruction (vanilla or Seamless/ERSC) traps into our VEH with its RIP +
// call stack -- no guessing which function does the deserialize. Win64 context field
// offsets (fixed by the ABI) + the debug-register encodings.
pub(crate) const EXCEPTION_SINGLE_STEP_CODE: u32 = 0x80000004;
pub(crate) const EXCEPTION_CONTINUE_EXECUTION: i32 = -1;
pub(crate) const CONTEXT_AMD64_SIZE: usize = 0x4d0;
pub(crate) const CONTEXT_FLAGS_OFFSET: usize = 0x30;
pub(crate) const CONTEXT_DR0_OFFSET: usize = 0x48;
pub(crate) const CONTEXT_DR6_OFFSET: usize = 0x68;
pub(crate) const CONTEXT_DR7_OFFSET: usize = 0x70;
pub(crate) const CONTEXT_RIP_OFFSET: usize = 0xf8;
/// CONTEXT_AMD64 (0x100000) | CONTEXT_DEBUG_REGISTERS (0x10).
pub(crate) const CONTEXT_DEBUG_REGISTERS_FLAG: u32 = 0x0010_0010;
/// DR7: L0 (bit0) enable DR0 local + R/W0=01 (data write, bits16-17) + LEN0=11
/// (4 bytes, bits18-19) = 0xd0001.
pub(crate) const DR7_C30_WRITE_WATCH: u64 = 0xd0001;
pub(crate) const DR7_DISARM: u64 = 0;
pub(crate) const DR6_CLEAR: u64 = 0;
/// DR6 bit0 set == the DR0 watchpoint condition was the cause.
pub(crate) const DR6_DR0_HIT_MASK: u64 = 0x1;
/// THREAD_SUSPEND_RESUME(0x2) | THREAD_GET_CONTEXT(0x8) | THREAD_SET_CONTEXT(0x10).
pub(crate) const THREAD_WATCH_ACCESS: u32 = 0x1a;
pub(crate) const TH32CS_SNAPTHREAD: u32 = 0x4;
pub(crate) const TOOLHELP_ALL_PROCESSES: u32 = 0;
pub(crate) const TOOLHELP_INVALID_SNAPSHOT: isize = -1;
pub(crate) const INVALID_THREAD_HANDLE: isize = 0;
pub(crate) const TOOLHELP_ITER_OK: i32 = 1;
pub(crate) const SET_THREAD_CONTEXT_OK: i32 = 1;
/// Cap watchpoint hit log lines (multiple c30 writes across a session).
pub(crate) const MAX_C30_WATCH_HITS: usize = 12;
pub(crate) const C30_WATCH_HIT_INCREMENT: usize = 1;
pub(crate) const C30_WATCH_NEVER_ARMED: usize = 0;
/// Re-arm cadence (frames) until the first hit, to cover load threads spawned after
/// the initial arm.
pub(crate) const C30_WATCH_REARM_INTERVAL: usize = 64;
pub(crate) const C30_WATCH_TICK_BIAS: usize = 1;
pub(crate) const C30_WATCH_ARM_COUNT_NONE: i32 = 0;
pub(crate) static C30_WATCH_LAST_ARM_TICK: AtomicUsize = AtomicUsize::new(C30_WATCH_NEVER_ARMED);
pub(crate) use er_telemetry_core::counters::C30_WATCH_HITS;
/// 16-byte alignment for the stack context buffer (Get/SetThreadContext require it);
/// mask = align-1. Over-allocate by CONTEXT_ALIGN then round the pointer up.
pub(crate) const CONTEXT_ALIGN: usize = 16;
pub(crate) const CONTEXT_ALIGN_MASK: usize = 0xf;
pub(crate) const CONTEXT_ZERO_FILL: u8 = 0;
pub(crate) const C30_WATCH_ARM_INCREMENT: i32 = 1;
/// OpenThread bInheritHandle = false.
pub(crate) const INHERIT_HANDLE_FALSE: i32 = 0;
/// Monotonic per-frame counter that paces the watchpoint re-arm cadence without
/// taking the EffectsState lock before the player check.
pub(crate) use er_telemetry_core::counters::C30_WATCH_FRAME_COUNTER;

// These globs put the extracted crates' constants into this flat namespace. Among them:
// - the in-memory TPF texture constants, `er_loading_portrait_core::tpf_textures`;
// - the menu input probe constants, `er_loading_portrait_core::menu_input_probe`;
// - the own-load pump table, crates/er-title-flow/src/constants_own_load_pump.rs;
// - the autoload table, crates/er-title-flow/src/constants_autoload_state.rs;
// - the return-title / session liveness table, crates/er-title-flow/src/constants_return_title.rs.
pub(crate) use er_loading_portrait_core::*;
pub(crate) use er_profile_summary_core::*;

pub(crate) use er_title_flow::*;

// Several of these modules re-export an `er_title_flow` name with `pub(crate) use` beside the
// constants it belongs with. The glob above already brings that name into this namespace, so the
// compiler counts the module's copy as unused; the re-exports stay where they are read.
#[allow(unused_imports)]
mod anti_debug;
#[allow(unused_imports)]
mod gaitem_restore;
#[allow(unused_imports)]
mod player_correctness;
#[allow(unused_imports)]
mod profile_render;
#[allow(unused_imports)]
mod render_handoff;
#[allow(unused_imports)]
mod software_breakpoints;
#[allow(unused_imports)]
mod stage2_menu_drive;
#[allow(unused_imports)]
mod stats_panel_background;
#[allow(unused_imports)]
mod stats_panel_text;
#[allow(unused_imports)]
mod switch_liveness;
#[allow(unused_imports)]
mod system_quit;

// The modules above keep this namespace flat: callers name their items as `constants::NAME`.
#[allow(unused_imports)]
pub(crate) use self::{
    anti_debug::*, gaitem_restore::*, player_correctness::*, profile_render::*, render_handoff::*,
    software_breakpoints::*, stage2_menu_drive::*, stats_panel_background::*, stats_panel_text::*,
    switch_liveness::*, system_quit::*,
};
