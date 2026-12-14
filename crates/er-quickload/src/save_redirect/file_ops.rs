use super::*;

use er_save_redirect::{
    SAVE_REDIRECT_ORIG_NTCREATEFILE, SAVE_REDIRECT_ORIG_NTQUERYVOLINFO,
    SAVE_REDIRECT_ORIG_SHGETFOLDERPATHW, SHGFP_MAX_PATH_W, SaveNtCreateDetourGuard,
    SaveRedirectHookDetours, classify_nt_create_file_save_path,
    fill_get_disk_free_space_ex_outputs, install_core_createfilew_hook,
    install_redirect_save_hooks_when_ready, is_ntquery_volume_free_space_class,
    nt_createfile_diag_hit_should_log, ntquery_volume_available_units,
    patch_ntquery_volume_free_space, shgetfolderpath_is_appdata_request,
    shgetfolderpath_staged_appdata_len, write_shgetfolderpath_staged_root,
};

type ShGetFolderPathWFn = unsafe extern "system" fn(isize, i32, isize, u32, *mut u16) -> i32;

/// SHGetFolderPathW detour: for CSIDL_APPDATA, return our staged root, so the game's save-dir
/// builder produces `<our_root>\EldenRing\<steamid>\...`. All other folders pass through.
pub(super) unsafe extern "system" fn save_redirect_shgetfolderpathw_hook(
    hwnd: isize,
    csidl: i32,
    token: isize,
    flags: u32,
    path: *mut u16,
) -> i32 {
    const S_OK: i32 = 0;
    // After the first load, revert to the real %APPDATA% (see `SAVE_FIRST_LOAD_DONE`).
    if shgetfolderpath_is_appdata_request(csidl) && !path.is_null() {
        SAVE_REDIRECT_SHGFP_APPDATA_REQUESTS.fetch_add(1, Ordering::SeqCst);
        let first_load_done = SAVE_FIRST_LOAD_DONE.load(Ordering::SeqCst);
        if first_load_done {
            SAVE_REDIRECT_SHGFP_FIRST_LOAD_DONE_BLOCKS.fetch_add(1, Ordering::SeqCst);
        } else if let Some(root) = SAVE_REDIRECT_DIR_W.get() {
            // The tree must exist before the game is told it is %APPDATA%.
            ensure_direct_stage_case_dirs();
            if let Some(n) = shgetfolderpath_staged_appdata_len(
                csidl,
                first_load_done,
                Some(root.len()),
                SHGFP_MAX_PATH_W,
            ) {
                let n = unsafe { write_shgetfolderpath_staged_root(path, root, n) };
                let prev = SAVE_REDIRECT_SHGFP_LOGGED.swap(1, Ordering::SeqCst);
                if prev == 0 {
                    // UTF-8 Lossy: log-only decode of the staged root for probe confirmation.
                    let shown = String::from_utf16_lossy(&root[..n]);
                    append_autoload_debug(format_args!(
                        "save-override: SHGetFolderPathW(CSIDL_APPDATA) -> staged root '{shown}' (game now builds all save paths under our tree)"
                    ));
                }
                return S_OK;
            }
        } else {
            SAVE_REDIRECT_SHGFP_NO_ROOT_BLOCKS.fetch_add(1, Ordering::SeqCst);
        }
    }
    let orig = SAVE_REDIRECT_ORIG_SHGETFOLDERPATHW.load(Ordering::SeqCst);
    let call: ShGetFolderPathWFn =
        unsafe { std::mem::transmute::<usize, ShGetFolderPathWFn>(orig) };
    unsafe { call(hwnd, csidl, token, flags, path) }
}

type NtCreateFileFn = unsafe extern "system" fn(
    *mut isize,
    u32,
    *const u8,
    *mut u8,
    *const i64,
    u32,
    u32,
    u32,
    u32,
    *const c_void,
    u32,
) -> i32;

/// NtCreateFile diagnostic detour: logs save-like opens (path contains "eldenring" or ends .sl2),
/// including whether the open is relative to a RootDirectory handle (the boot save read happens
/// below Win32). Calls the original unchanged.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe extern "system" fn save_ntcreatefile_diag_hook(
    handle: *mut isize,
    access: u32,
    object_attributes: *const u8,
    iosb: *mut u8,
    alloc: *const i64,
    file_attrs: u32,
    share: u32,
    disposition: u32,
    options: u32,
    ea: *const c_void,
    ea_len: u32,
) -> i32 {
    // OBJECT_ATTRIBUTES (x64): +0x08 RootDirectory (handle), +0x10 ObjectName (PUNICODE_STRING).
    // UNICODE_STRING (x64): +0x00 Length(u16 bytes), +0x08 Buffer(PWSTR).
    // Captured pre-call, logged with the NTSTATUS after the original returns.
    // Re-entrancy (see `reentry.rs`): kernel32's `CreateFileW` calls this, so a nested entry is the
    // ntdll leg of an open already handled above; pass straight through. The token adds no depth,
    // or every healthy open would read depth 2 and defeat the max-depth alarm.
    let ntdll_detour = SaveNtCreateDetourGuard::enter();
    if ntdll_detour.is_reentrant() {
        let orig = SAVE_REDIRECT_ORIG_NTCREATEFILE.load(Ordering::SeqCst);
        let call: NtCreateFileFn = unsafe { std::mem::transmute::<usize, NtCreateFileFn>(orig) };
        return unsafe {
            call(
                handle,
                access,
                object_attributes,
                iosb,
                alloc,
                file_attrs,
                share,
                disposition,
                options,
                ea,
                ea_len,
            )
        };
    }
    // The outermost entry may stage (see `OutermostDetourBody`); an ntdll-only open of the stage
    // tree is staged before the original runs.
    let _outermost = OutermostDetourBody::enter();
    let mut save_diag: Option<(String, bool, bool)> = None;
    if !object_attributes.is_null() {
        let objname = unsafe { *(object_attributes.add(0x10) as *const usize) } as *const u8;
        if !objname.is_null() {
            let len_bytes = unsafe { *(objname as *const u16) } as usize;
            let buf = unsafe { *(objname.add(0x08) as *const usize) } as *const u16;
            if !buf.is_null() && (2..0x2000).contains(&len_bytes) {
                let nwch = len_bytes / 2;
                let path = unsafe { std::slice::from_raw_parts(buf, nwch) };
                // The capped log budget goes to ER0000.sl2 opens: early boot churns hundreds of
                // "eldenring"-dir opens (graphicsconfig.xml, etc.).
                let diag = classify_nt_create_file_save_path(path, access);
                if diag.should_wait_for_missing_save_dialog() {
                    wait_for_missing_save_dialog_if_pending(path);
                }
                if diag.should_observe_steam_id() {
                    observe_steam_id64_from_save_path(path);
                    if diag.should_normalize_on_read()
                        && let Ok(base) = game_module_base()
                    {
                        normalize_env_save_file_to_active_steam_id_once(
                            base,
                            "ntcreatefile-save-open",
                        );
                    }
                }
                if diag.should_capture_diag_log(
                    SAVE_NTCREATE_DIAG_LOGGED.load(Ordering::SeqCst),
                    SAVE_NTCREATE_DIAG_MAX,
                ) {
                    // UTF-8 Lossy: log-only decode of an NT path for probe diagnosis.
                    save_diag = Some((String::from_utf16_lossy(path), diag.is_sl2, diag.is_write));
                }
            }
        }
    }
    let orig = SAVE_REDIRECT_ORIG_NTCREATEFILE.load(Ordering::SeqCst);
    let call: NtCreateFileFn = unsafe { std::mem::transmute::<usize, NtCreateFileFn>(orig) };
    let ret = unsafe {
        call(
            handle,
            access,
            object_attributes,
            iosb,
            alloc,
            file_attrs,
            share,
            disposition,
            options,
            ea,
            ea_len,
        )
    };
    if let Some((p, is_sl2, is_write)) = save_diag {
        // First 8 .sl2 opens, then power-of-two hit counts (bounded at SAVE_NTCREATE_DIAG_MAX).
        let hits = SAVE_NTCREATE_DIAG_LOGGED.fetch_add(1, Ordering::SeqCst) + 1;
        if nt_createfile_diag_hit_should_log(hits) {
            // is_write keys off GENERIC_WRITE (0x40000000) or FILE_WRITE_DATA (0x2).
            append_autoload_debug(format_args!(
                "save-override: NtCreateFile diag access=0x{access:x} disp={disposition} opts=0x{options:x} write={is_write} sl2={is_sl2} diag_hits={hits} '{p}'"
            ));
        }
    }
    ret
}

/// GetDiskFreeSpaceExW detour: report ample free space (Wine returns 0 on the Z:->/home drive,
/// failing the save-commit precheck with a corrupted-save loop).
pub(super) unsafe extern "system" fn save_redirect_getdiskfreew_hook(
    lp_dir: *const u16,
    free_avail: *mut u64,
    total: *mut u64,
    total_free: *mut u64,
) -> i32 {
    // Every call: the precheck may pass the bare drive root (diag: it never matched an eldenring
    // filter). Logs the first few paths.
    unsafe { fill_get_disk_free_space_ex_outputs(free_avail, total, total_free) };
    let d = SAVE_DISKFREE_LOGGED.fetch_add(1, Ordering::SeqCst);
    if d < 6 {
        let len = unsafe { wide_len(lp_dir) };
        // UTF-8 Lossy: log-only decode of the free-space query path for probe confirmation.
        let p = if len != 0 {
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(lp_dir, len) })
        } else {
            String::new()
        };
        append_autoload_debug(format_args!(
            "save-override: GetDiskFreeSpaceExW #{d} '{p}' -> ample free (unblock save-commit precheck)"
        ));
    }
    1 // True
}

type NtQueryVolumeInfoFn = unsafe extern "system" fn(isize, *mut u8, *mut u8, u32, u32) -> i32;

/// NtQueryVolumeInformationFile detour: override the available free-space units for the size info
/// classes (Wine reports 0 free on the Z: staged drive).
pub(super) unsafe extern "system" fn save_redirect_ntqueryvolinfo_hook(
    handle: isize,
    iosb: *mut u8,
    fs_info: *mut u8,
    length: u32,
    fs_class: u32,
) -> i32 {
    let orig = SAVE_REDIRECT_ORIG_NTQUERYVOLINFO.load(Ordering::SeqCst);
    let call: NtQueryVolumeInfoFn =
        unsafe { std::mem::transmute::<usize, NtQueryVolumeInfoFn>(orig) };
    let ret = unsafe { call(handle, iosb, fs_info, length, fs_class) };
    // Log only the free-space classes (3/7), capped; early boot spams class=1.
    // pre_avail_units is Wine's value.
    if is_ntquery_volume_free_space_class(fs_class) {
        let d = SAVE_VOLINFO_LOGGED.load(Ordering::SeqCst);
        if d < 40 {
            SAVE_VOLINFO_LOGGED.store(d + 1, Ordering::SeqCst);
            let avail = unsafe { ntquery_volume_available_units(ret, fs_info, length, fs_class) }
                .unwrap_or(-1);
            append_autoload_debug(format_args!(
                "save-override: NtQueryVolumeInformationFile diag class={fs_class} len={length} ret=0x{ret:x} pre_avail_units={avail}"
            ));
        }
    }
    if unsafe { patch_ntquery_volume_free_space(ret, fs_info, length, fs_class) } {
        let d = SAVE_VOLINFO_LOGGED.fetch_add(1, Ordering::SeqCst);
        if d < 4 {
            append_autoload_debug(format_args!(
                "save-override: NtQueryVolumeInformationFile class={fs_class} -> ample free units (unblock save-commit precheck) #{d}"
            ));
        }
    }
    ret
}

/// True under Wine/Proton (ntdll exports `wine_get_version`). The free-space overrides run only
/// there; on native Windows they would mask a real disk-full.
pub(crate) fn running_under_wine() -> bool {
    unsafe { module_proc(b"ntdll.dll\0", b"wine_get_version\0") != HOOK_ORIGINAL_UNSET }
}

/// Resolve an export address from an already-loaded module (NUL-terminated ASCII names). 0 if the
/// module isn't loaded or the export is absent.
pub(super) unsafe fn module_proc(module_name: &[u8], proc_name: &[u8]) -> usize {
    let module = match unsafe { GetModuleHandleA(PCSTR::from_raw(module_name.as_ptr())) } {
        Ok(m) => m,
        Err(_) => return HOOK_ORIGINAL_UNSET,
    };
    match unsafe { GetProcAddress(module, PCSTR::from_raw(proc_name.as_ptr())) } {
        Some(p) => p as usize,
        None => HOOK_ORIGINAL_UNSET,
    }
}

/// Resolve a kernel32 export address by name (NUL-terminated ASCII). 0 if unavailable.
unsafe fn kernel32_proc(name: &[u8]) -> usize {
    unsafe { module_proc(b"kernel32.dll\0", name) }
}

/// Install the CreateFileW detour alone, in every save mode: the save-destination commit rides it.
/// Without `SAVE_REDIRECT_DIR_W` or an armed destination window it only observes. The rest of
/// `install_save_redirect_hooks`, including the Wine-only free-space overrides, stays gated.
/// Idempotent.
pub(crate) fn install_save_file_core_hooks() {
    unsafe {
        install_core_createfilew_hook(
            &SAVE_HOOK_INSTALL_STATE,
            save_redirect_createfilew_hook as *mut c_void,
            |name| kernel32_proc(name),
            |message| append_autoload_debug(format_args!("{message}")),
        );
    }
}

/// True once the core `kernel32!CreateFileW` detour is live.
///
/// The OS file dialog waits on this: `MH_ApplyQueued` suspends every other thread and allocates
/// while they are frozen, which could deadlock against a thread parked inside comdlg32.
pub(crate) fn save_file_core_hooks_live() -> bool {
    SAVE_HOOK_INSTALL_STATE.core_createfilew_installed()
}

pub(crate) fn install_save_redirect_hooks() {
    // Not installed while the missing-save picker is pending (the title must finish its no-save
    // boot); `complete_missing_save_selection_from_picker` calls this again (Once-guarded).
    unsafe {
        install_redirect_save_hooks_when_ready(
            &SAVE_HOOK_INSTALL_STATE,
            SAVE_REDIRECT_DIR_W.get().is_some(),
            save_trace_enabled(),
            SaveRedirectHookDetours {
                copyfilew: save_redirect_copyfilew_hook as *mut c_void,
                get_file_attributes_w: save_redirect_getattrw_hook as *mut c_void,
                get_file_attributes_ex_w: save_redirect_getattrexw_hook as *mut c_void,
                find_first_file_w: save_redirect_findfirstw_hook as *mut c_void,
                get_disk_free_space_ex_w: save_redirect_getdiskfreew_hook as *mut c_void,
                sh_get_folder_path_w: save_redirect_shgetfolderpathw_hook as *mut c_void,
                nt_query_volume_information_file: save_redirect_ntqueryvolinfo_hook as *mut c_void,
                nt_create_file: save_ntcreatefile_diag_hook as *mut c_void,
            },
            running_under_wine(),
            |name| kernel32_proc(name),
            |name| module_proc(b"shell32.dll\0", name),
            |name| module_proc(b"ntdll.dll\0", name),
            install_save_file_core_hooks,
            |message| append_autoload_debug(format_args!("{message}")),
        );
    }
}
