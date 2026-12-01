//! Raw Win32 FFI declarations and the ABI structs the crash logger and watchpoints read.

use std::ffi::c_void;

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, hooks::*, telemetry::*};

#[cfg(windows)]
unsafe extern "system" {
    pub(crate) fn RtlCaptureStackBackTrace(
        frames_to_skip: u32,
        frames_to_capture: u32,
        backtrace: *mut *mut c_void,
        backtrace_hash: *mut u32,
    ) -> u16;
}

/// Vectored exception handler signature: receives EXCEPTION_POINTERS, returns a
/// disposition (EXCEPTION_CONTINUE_SEARCH to leave behavior unchanged).
pub(crate) type VectoredHandler = unsafe extern "system" fn(*mut ExceptionPointersMin) -> i32;

#[cfg(windows)]
unsafe extern "system" {
    pub(crate) fn AddVectoredExceptionHandler(first: u32, handler: VectoredHandler) -> *mut c_void;
}

// USER32 calls for replicating the boot-movie WNDPROC's WM_CLOSE teardown (hide + repaint the
// movie window, HWND read from the movie object at M+8). The four window calls have no live caller.
#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    #[allow(dead_code)]
    pub(crate) fn GetSystemMenu(hwnd: *mut c_void, brevert: i32) -> *mut c_void;
    #[allow(dead_code)]
    pub(crate) fn DeleteMenu(hmenu: *mut c_void, uposition: u32, uflags: u32) -> i32;
    #[allow(dead_code)]
    pub(crate) fn ShowWindow(hwnd: *mut c_void, ncmdshow: i32) -> i32;
    #[allow(dead_code)]
    pub(crate) fn UpdateWindow(hwnd: *mut c_void) -> i32;
    pub(crate) fn VirtualProtect(
        addr: *mut c_void,
        size: usize,
        new_protect: u32,
        old_protect: *mut u32,
    ) -> i32;
    /// Flush the CPU instruction cache after patching executable code so threads see the
    /// new bytes (current-process pseudo-handle -1; null base + 0 size = whole process).
    pub(crate) fn FlushInstructionCache(process: isize, base: *const c_void, size: usize) -> i32;
    /// Fault-tolerant read: false on unmapped/freed memory instead of an access violation. Live
    /// callers use er-game-base's copy.
    #[allow(dead_code)]
    pub(crate) fn ReadProcessMemory(
        process: isize,
        base: *const c_void,
        buffer: *mut c_void,
        size: usize,
        read: *mut usize,
    ) -> i32;
}

/// EXCEPTION_RECORD (Win64) through `ExceptionInformation` (`EXCEPTION_MAXIMUM_PARAMETERS` = 15).
/// repr(C) pads 4 bytes after `number_parameters`, putting `exception_information` at ABI offset 0x20.
#[repr(C)]
pub(crate) struct ExceptionRecordMin {
    pub(crate) exception_code: u32,
    pub(crate) exception_flags: u32,
    pub(crate) next_record: *mut ExceptionRecordMin,
    pub(crate) exception_address: *mut c_void,
    pub(crate) number_parameters: u32,
    pub(crate) exception_information: [usize; 15],
}

/// Minimal EXCEPTION_POINTERS: the record and context pointers.
#[repr(C)]
pub(crate) struct ExceptionPointersMin {
    pub(crate) exception_record: *mut ExceptionRecordMin,
    pub(crate) context_record: *mut c_void,
}

/// THREADENTRY32 (ToolHelp): only the fields the watchpoint arming reads/sets.
#[repr(C)]
pub(crate) struct ThreadEntry32 {
    pub(crate) dw_size: u32,
    pub(crate) cnt_usage: u32,
    pub(crate) th32_thread_id: u32,
    pub(crate) th32_owner_process_id: u32,
    pub(crate) tpbase_pri: i32,
    pub(crate) delta_pri: i32,
    pub(crate) dw_flags: u32,
}

/// SYSTEMTIME (kernel32 `GetLocalTime`), for the wall-clock stamp on each DLL log line.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct SystemTimeMin {
    pub(crate) w_year: u16,
    pub(crate) w_month: u16,
    pub(crate) w_day_of_week: u16,
    pub(crate) w_day: u16,
    pub(crate) w_hour: u16,
    pub(crate) w_minute: u16,
    pub(crate) w_second: u16,
    pub(crate) w_milliseconds: u16,
}

// Wall clock and own module path for the log header (the path lets the build be md5'd).
#[cfg(windows)]
unsafe extern "system" {
    pub(crate) fn GetLocalTime(time: *mut SystemTimeMin);
    pub(crate) fn GetModuleFileNameW(module: isize, filename: *mut u16, size: u32) -> u32;
    /// Clean process exit; flushes file buffers, so an issued quit-save persists. Passes through our
    /// exit-path hook.
    pub(crate) fn ExitProcess(code: u32) -> !;
}

// ToolHelp thread enumeration and debug registers for the GameMan+0xc30 write watchpoint.
#[cfg(windows)]
unsafe extern "system" {
    pub(crate) fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> isize;
    pub(crate) fn Thread32First(snapshot: isize, entry: *mut ThreadEntry32) -> i32;
    pub(crate) fn Thread32Next(snapshot: isize, entry: *mut ThreadEntry32) -> i32;
    pub(crate) fn OpenThread(access: u32, inherit: i32, thread_id: u32) -> isize;
    pub(crate) fn SuspendThread(thread: isize) -> u32;
    pub(crate) fn ResumeThread(thread: isize) -> u32;
    pub(crate) fn GetThreadContext(thread: isize, context: *mut c_void) -> i32;
    pub(crate) fn SetThreadContext(thread: isize, context: *const c_void) -> i32;
    pub(crate) fn GetCurrentThreadId() -> u32;
    pub(crate) fn CloseHandle(handle: isize) -> i32;
}
