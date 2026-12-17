
// Re-exported from `er_game_base::stack` for the `crate::crashlog::` call sites.
pub(crate) use er_game_base::stack::{callstack_contains_game_rva, trace_first_game_caller_rva};

// The loader walk behind `modbt=[...]` and its address lookup, shared with er-crash-logging-core.
use er_game_base::mem::{loaded_modules, module_for_addr};

/// Port of ProDebug's patchDbgChecks: scan the game's `.text` (from `game_module_base`, not
/// `GetModuleHandle(NULL)`) for the timed anti-debug patterns in ANTI_ANTIDEBUG_CHECKS and patch
/// their branch offsets, so debug exceptions reach our VEH. Runs once.
pub(crate) unsafe fn apply_anti_antidebug_once(base: usize) {
    if ANTI_ANTIDEBUG_APPLIED.swap(ANTI_ANTIDEBUG_STEP, Ordering::SeqCst)
        != ANTI_ANTIDEBUG_NOT_APPLIED
    {
        return;
    }
    let Some((start, len)) = er_game_base::pe::text_section(base) else {
        append_crash_log(format_args!(
            "anti-antidebug: .text not found at base=0x{base:x}"
        ));
        return;
    };
    let text = unsafe { std::slice::from_raw_parts(start as *const u8, len) };
    for (find_spec, patch_spec) in ANTI_ANTIDEBUG_CHECKS {
        let find = parse_byte_pattern(find_spec);
        let patch = parse_byte_pattern(patch_spec);
        let plen = find.len();
        let Some(Some(first)) = find.first().copied() else {
            continue;
        };
        if plen == ANTI_ANTIDEBUG_COUNT_INIT || plen > len {
            continue;
        }
        let mut count = ANTI_ANTIDEBUG_COUNT_INIT;
        let mut i = ANTI_ANTIDEBUG_COUNT_INIT;
        while i + plen <= len {
            if text[i] == first {
                let matched = find
                    .iter()
                    .enumerate()
                    .all(|(j, pat)| pat.is_none_or(|b| text[i + j] == b));
                if matched {
                    let match_addr = start + i;
                    for (j, pat) in patch.iter().enumerate() {
                        if let Some(b) = pat {
                            unsafe { write_code_byte(match_addr + j, *b) };
                        }
                    }
                    count += ANTI_ANTIDEBUG_STEP;
                }
            }
            i += ANTI_ANTIDEBUG_STEP;
        }
        append_crash_log(format_args!(
            "anti-antidebug: patched {count} site(s) for pattern 0x{first:x} (len {plen})"
        ));
    }
    unsafe {
        FlushInstructionCache(
            ER_CURRENT_PROCESS_PSEUDO_HANDLE,
            std::ptr::null(),
            FLUSH_WHOLE_PROCESS_SIZE,
        )
    };
    append_crash_log(format_args!(
        "anti-antidebug: done over .text 0x{start:x}..0x{:x}",
        start + len
    ));
}

/// One process-exit entry point to hook: log label, the module and export names to resolve it
/// through (both NUL-terminated for the ANSI loader calls), our detour, and the slot the
/// trampoline is stored in.
type CrashExitTarget = (
    &'static str,
    &'static [u8],
    &'static [u8],
    *mut c_void,
    &'static AtomicUsize,
);

/// Install the crash/exit logger: a vectored handler for access violations plus
/// MinHooks on the process-exit paths. The exit hooks catch a clean watchdog
/// termination (ExitProcess) that no exception debugger can observe, and record
/// which game code requested the exit.
pub(crate) fn install_crash_logger() {
    CRASH_LOGGER_INSTALLED.call_once(|| {
        // First, so a later "running" outcome means no exit path ran, not "never installed".
        mark_run_started();
        // Before the VEH, so a fault during install is still classified.
        install_fatal_exception_filter();
        unsafe { AddVectoredExceptionHandler(VECTORED_FIRST_HANDLER, crash_vectored_handler) };
        match unsafe { MH_Initialize() } {
            MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
            status => append_crash_log(format_args!(
                "crash-logger MH_Initialize failed: {status:?}"
            )),
        }
        let targets: [CrashExitTarget; CRASH_EXIT_TARGET_COUNT] = [
            (
                "ExitProcess",
                b"kernel32.dll\0",
                b"ExitProcess\0",
                exit_process_hook as *mut c_void,
                &ORIGINAL_EXIT_PROCESS,
            ),
            (
                "TerminateProcess",
                b"kernel32.dll\0",
                b"TerminateProcess\0",
                terminate_process_hook as *mut c_void,
                &ORIGINAL_TERMINATE_PROCESS,
            ),
            (
                "RtlExitUserProcess",
                b"ntdll.dll\0",
                b"RtlExitUserProcess\0",
                rtl_exit_user_process_hook as *mut c_void,
                &ORIGINAL_RTL_EXIT_USER_PROCESS,
            ),
            (
                "NtTerminateProcess",
                b"ntdll.dll\0",
                b"NtTerminateProcess\0",
                nt_terminate_process_hook as *mut c_void,
                &ORIGINAL_NT_TERMINATE_PROCESS,
            ),
        ];
        for (name, module, proc, hook_impl, original) in targets {
            match safe_input_proc(module, proc) {
                Ok(target) => unsafe {
                    create_and_apply_single_hook(name, target, hook_impl, original)
                },
                Err(error) => {
                    append_crash_log(format_args!("crash-logger resolve {name} failed: {error}"))
                }
            }
        }
        // Hook the assert wrapper by absolute address (not an export) to capture
        // the failing assertion before its deliberate crash.
        match game_module_base() {
            Ok(base) => unsafe {
                create_and_apply_single_hook(
                    "AssertWrapper",
                    (base + ASSERT_WRAPPER_RVA) as *mut c_void,
                    assert_wrapper_hook as *mut c_void,
                    &ORIGINAL_ASSERT_WRAPPER,
                )
            },
            Err(error) => append_crash_log(format_args!(
                "crash-logger assert-wrapper base failed: {error}"
            )),
        }
        append_crash_log(format_args!(
            "crash logger installed (VEH + exit-path hooks + assert wrapper)"
        ));
    });
}

pub(crate) unsafe fn object_vtable_summary(ptr: *mut c_void) -> String {
    if ptr.is_null() {
        return "vtable_rva=null".to_owned();
    }
    let vtable = unsafe { *(ptr as *const usize) };
    let rva = game_module_base()
        .ok()
        .and_then(|module_base| vtable.checked_sub(module_base));
    rva.map_or_else(
        || format!("vtable=0x{vtable:x} vtable_rva=unknown"),
        |value| format!("vtable=0x{vtable:x} vtable_rva=0x{value:x}"),
    )
}

#[cfg(windows)]
pub(crate) fn trace_callers_summary() -> String {
    let mut frames = [std::ptr::null_mut::<c_void>(); STACK_TRACE_FRAME_COUNT];
    let captured = unsafe {
        RtlCaptureStackBackTrace(
            STACK_TRACE_FRAMES_TO_SKIP,
            frames.len() as u32,
            frames.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    } as usize;
    // Resolve against the real game module base (not GetModuleHandleA(NULL), which under Wine can
    // return the EXE or fail) and annotate frames that fall in our relocated DLL as `self+RVA`.
    let game_base = game_module_base().unwrap_or(NULL_MODULE_BASE);
    let callers = frames
        .iter()
        .take(captured)
        .enumerate()
        .map(|(index, frame)| {
            let address = *frame as usize;
            let tag = annotate_addr(address, game_base);
            format!("#{index}=0x{address:x}{tag}")
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("callers=[{callers}]")
}

/// GX command-queue producer attribution (`gx_reserve_cmd_queue_slot_hook`): `(producer_rva,
/// self_in_stack)` -- the first game `.text` return RVA outside `wrapper_rvas` (the reserve/enqueue
/// band), and whether a frame of our own DLL lies below the game code. Self frames count only after
/// a non-self frame, since the leading frames are this helper and the detour. `producer_rva` is 0
/// when no game frame qualified.
#[cfg(windows)]
pub(crate) fn stack_producer_rva(wrapper_rvas: std::ops::Range<usize>) -> (usize, bool) {
    let mut frames = [std::ptr::null_mut::<c_void>(); STACK_TRACE_FRAME_COUNT];
    let captured = unsafe {
        RtlCaptureStackBackTrace(
            STACK_TRACE_FRAMES_TO_SKIP,
            frames.len() as u32,
            frames.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    } as usize;
    let game_base = game_module_base().unwrap_or(NULL_MODULE_BASE);
    let self_base = SELF_DLL_BASE.load(Ordering::SeqCst);
    let self_size = SELF_DLL_SIZE.load(Ordering::SeqCst);
    let mut producer = 0usize;
    let mut self_in_stack = false;
    let mut past_own_prefix = false;
    for frame in frames.iter().take(captured) {
        let address = *frame as usize;
        if self_base != NULL_MODULE_BASE && address.wrapping_sub(self_base) < self_size {
            if past_own_prefix {
                self_in_stack = true;
            }
            continue;
        }
        past_own_prefix = true;
        if game_base == NULL_MODULE_BASE {
            continue;
        }
        let Some(rva) = address.checked_sub(game_base) else {
            continue;
        };
        if !(AV_GAME_TEXT_RVA_MIN..AV_GAME_TEXT_RVA_MAX).contains(&rva)
            || wrapper_rvas.contains(&rva)
        {
            continue;
        }
        if producer == 0 {
            producer = rva;
        }
    }
    (producer, self_in_stack)
}

#[cfg(not(windows))]
pub(crate) fn trace_callers_summary() -> String {
    "callers=[]".to_owned()
}
