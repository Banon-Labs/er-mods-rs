use super::*;
use core::sync::atomic::AtomicUsize;
use er_game_base::reentry::ReentryLatch;

pub(crate) fn install_title_menu_resource_acquire_observer_hook() {
    if TITLE_MENU_RESOURCE_ACQUIRE_INSTALLED.load(Ordering::SeqCst) != 0
        && TITLE_SCALEFORM_FILE_OPEN_INSTALLED.load(Ordering::SeqCst) != 0
        && TITLE_SCALEFORM_RESOURCE_CTOR_INSTALLED.load(Ordering::SeqCst) != 0
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "title-resource-observer: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    // Three independent observers: each address resolves into an `Option` and a refused one is
    // skipped alone. The Scaleform file-open row is shared with er-armament-icons through the hook
    // union, so letting one refusal abort the others would silently break that DLL too.
    let resolve = |rva: u32, label: &str| -> Option<usize> {
        match game_rva(rva) {
            Ok(addr) => Some(addr),
            Err(_) => {
                append_autoload_debug(format_args!(
                    "title-resource-observer: REFUSED {label} -- rva 0x{rva:x} is refused on the running build (not 2.7.2.0); the other observers are unaffected"
                ));
                None
            }
        }
    };
    let addr = resolve(
        TITLE_MENU_RESOURCE_ACQUIRE_RVA as u32,
        "AcquireMenuResource",
    );
    let file_open_addr = resolve(TITLE_SCALEFORM_FILE_OPEN_RVA as u32, "Scaleform file-open");
    let resource_ctor_addr = resolve(
        TITLE_SCALEFORM_RESOURCE_CTOR_RVA as u32,
        "Scaleform resource-ctor",
    );
    // Per-hook outcomes, not one shared `ok`: AcquireMenuResource drives the loading bar's
    // acquiring-assets phase, the file-open counter drives the menu-UI phase, and the resource-ctor
    // observer drives neither. A shared flag in front of `MH_ApplyQueued` lets one refused address
    // leave the others queued and never enabled (the shape `scripts/check-hook-batch-abort.py`
    // refuses). Each `*_INSTALLED` latch is set only for the hook that queued.
    let mut acquire_queued = false;
    let mut resource_ctor_queued = false;
    if let Some(addr) = addr
        && TITLE_MENU_RESOURCE_ACQUIRE_INSTALLED.load(Ordering::SeqCst) == 0
    {
        match unsafe {
            MhHook::new(
                addr as *mut c_void,
                title_menu_resource_acquire_observer_hook as *mut c_void,
            )
        } {
            Ok(hook) => {
                TITLE_MENU_RESOURCE_ACQUIRE_ORIG
                    .store(hook.trampoline() as usize, Ordering::SeqCst);
                match unsafe { hook.queue_enable() } {
                    Ok(()) => acquire_queued = true,
                    Err(status) => append_autoload_debug(format_args!(
                        "title-resource-observer: AcquireMenuResource queue_enable failed: {status:?}; the other observers are unaffected"
                    )),
                }
                crate::mh::leak_installed_hook(hook);
            }
            Err(status) => {
                append_autoload_debug(format_args!(
                    "title-resource-observer: AcquireMenuResource MhHook::new failed: {status:?}; the other observers are unaffected"
                ));
            }
        }
    }
    // `er-armament-icons` detours this same Scaleform file-open wrapper. Two bare `MhHook`s on one
    // prologue let the second installer overwrite the first's trampoline (measured 2026-08-23:
    // `file_open_observer_installed = true` with `file_open_hits = 0` for an entire session, every
    // GFx swap rendered vanilla, nothing logged). The union makes install order irrelevant: the
    // first registrant owns the real trampoline, later ones chain, and the companion reaches it
    // through the `er_effects_union_register_2720` export. The union enables immediately, so this
    // hook sits outside the `MH_ApplyQueued` batch.
    if let Some(file_open_addr) = file_open_addr
        && TITLE_SCALEFORM_FILE_OPEN_INSTALLED.load(Ordering::SeqCst) == 0
    {
        match unsafe {
            crate::mh::register_union_hook(
                file_open_addr,
                title_scaleform_file_open_observer_hook,
                &TITLE_SCALEFORM_FILE_OPEN_ORIG,
            )
        } {
            Ok(()) => TITLE_SCALEFORM_FILE_OPEN_INSTALLED.store(1, Ordering::SeqCst),
            Err(status) => {
                append_autoload_debug(format_args!(
                    "title-resource-observer: Scaleform file-open union register failed: {status:?}; the other observers are unaffected"
                ));
            }
        }
    }
    if let Some(resource_ctor_addr) = resource_ctor_addr
        && TITLE_SCALEFORM_RESOURCE_CTOR_INSTALLED.load(Ordering::SeqCst) == 0
    {
        match unsafe {
            MhHook::new(
                resource_ctor_addr as *mut c_void,
                title_scaleform_resource_ctor_observer_hook as *mut c_void,
            )
        } {
            Ok(hook) => {
                TITLE_SCALEFORM_RESOURCE_CTOR_ORIG
                    .store(hook.trampoline() as usize, Ordering::SeqCst);
                match unsafe { hook.queue_enable() } {
                    Ok(()) => resource_ctor_queued = true,
                    Err(status) => append_autoload_debug(format_args!(
                        "title-resource-observer: Scaleform resource-ctor queue_enable failed: {status:?}; the other observers are unaffected"
                    )),
                }
                crate::mh::leak_installed_hook(hook);
            }
            Err(status) => {
                append_autoload_debug(format_args!(
                    "title-resource-observer: Scaleform resource-ctor MhHook::new failed: {status:?}; the other observers are unaffected"
                ));
            }
        }
    }
    if !(acquire_queued || resource_ctor_queued) {
        return;
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            // These latches also guard re-entry, so a refused observer left unset can retry later.
            if acquire_queued {
                TITLE_MENU_RESOURCE_ACQUIRE_INSTALLED.store(1, Ordering::SeqCst);
            }
            // file-open is not set here: the union already enabled and flagged it above.
            if resource_ctor_queued {
                TITLE_SCALEFORM_RESOURCE_CTOR_INSTALLED.store(1, Ordering::SeqCst);
            }
            append_autoload_debug(format_args!(
                "title-resource-observer: AcquireMenuResource {addr:x?}, Scaleform file-open {file_open_addr:x?}, resource-ctor {resource_ctor_addr:x?} (None = refused for this build); queued=acquire:{acquire_queued} resource_ctor:{resource_ctor_queued}; observe-only"
            ));
        }
        status => append_autoload_debug(format_args!(
            "title-resource-observer: MH_ApplyQueued failed: {status:?}"
        )),
    }
}

pub(crate) unsafe extern "system" fn title_scaleform_bind_observer_hook(owner: usize, pair: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let symbol_ptr = unsafe { read_native_dlstring_ascii_ptr(pair) };
    let target_ptr = unsafe { read_native_dlstring_ascii_ptr(pair + 0x30) };
    let hit = TITLE_SCALEFORM_BIND_OBSERVER_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    TITLE_SCALEFORM_BIND_OBSERVER_LAST_OWNER.store(owner, Ordering::SeqCst);
    TITLE_SCALEFORM_BIND_OBSERVER_LAST_PAIR.store(pair, Ordering::SeqCst);
    TITLE_SCALEFORM_BIND_OBSERVER_LAST_SYMBOL_PTR.store(symbol_ptr, Ordering::SeqCst);
    TITLE_SCALEFORM_BIND_OBSERVER_LAST_TARGET_PTR.store(target_ptr, Ordering::SeqCst);
    let interesting = unsafe { bounded_ascii_contains(symbol_ptr, b"menu_") }
        || unsafe { bounded_ascii_contains(target_ptr, b"systex") }
        || unsafe { bounded_ascii_contains(symbol_ptr, b"title") }
        || unsafe { bounded_ascii_contains(symbol_ptr, b"profile") };
    if unsafe { bounded_ascii_contains(target_ptr, b"systex") } {
        TITLE_SCALEFORM_BIND_OBSERVER_SYSTEX_HITS.fetch_add(1, Ordering::SeqCst);
    }
    // Stats-panel neutral background: redirect each per-slot face bind
    // `menu_dummyprofileface_NN -> systex_menu_profileMM` to our registered key
    // `STATS_PANEL_SYSTEX_KEYS[MM]`. The dummy-face shapes are the visible per-row boxes (05_010 RE
    // 2026-07-04), so the Scaleform repo miss on our key bridges to our GPU texture. Fires on every
    // bind (the list re-binds as it scrolls); the in-place DLString rewrite is idempotent. Gated per
    // slot on the registered bit so it never points at an unregistered key.
    let mut rewritten_visible_profile_surface = false;
    let _ = (
        TITLE_PROFILE_VISIBLE_SURFACE_SYMBOL,
        ER_TPF_COVER_SYSTEX_KEY,
    );
    if stats_panel_enabled()
        && unsafe { bounded_ascii_contains(symbol_ptr, b"dummyprofileface") }
        && let Some(slot) = unsafe { systex_profile_target_slot(target_ptr) }
        && let Some(key) = er_loading_portrait_core::stats_panel_registered_systex_key(
            slot,
            STATS_PANEL_TEX_REGISTERED_MASK.load(Ordering::SeqCst),
        )
        && unsafe { rewrite_native_dlstring_ascii(pair + 0x30, key) }.is_some()
    {
        rewritten_visible_profile_surface = true;
        let prev = STATS_PANEL_BIND_REDIRECT_MASK.fetch_or(1 << slot, Ordering::SeqCst);
        let n = STATS_PANEL_BIND_REDIRECTS.fetch_add(1, Ordering::SeqCst) + 1;
        // One line per slot, not one per bind.
        if prev & (1 << slot) == 0 {
            append_autoload_debug(format_args!(
                "stats-panel: redirected slot {slot} face bind target -> '{key}' (redirects={n} mask=0x{:x})",
                STATS_PANEL_BIND_REDIRECT_MASK.load(Ordering::SeqCst)
            ));
        }
    }
    if interesting && hit <= 128 {
        let mut sym = [0u8; 96];
        let mut tgt = [0u8; 96];
        let sn = unsafe { copy_ascii_preview(symbol_ptr, &mut sym) };
        let tn = unsafe { copy_ascii_preview(target_ptr, &mut tgt) };
        let sym = core::str::from_utf8(&sym[..sn]).unwrap_or("?");
        let tgt = core::str::from_utf8(&tgt[..tn]).unwrap_or("?");
        append_autoload_debug(format_args!(
            "title-cover-part-b: observed native Scaleform bind owner=0x{owner:x} pair=0x{pair:x} symbol='{sym}' target='{tgt}' rewritten_visible_profile_surface={rewritten_visible_profile_surface} hit={hit}"
        ));
    }
    let orig = TITLE_SCALEFORM_BIND_OBSERVER_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize, usize) = unsafe { std::mem::transmute(orig) };
        unsafe { f(owner, pair) };
    }
}

pub(crate) unsafe extern "system" fn title_flow_context_record_regulation_fix_hook(tfc: usize) {
    let base = game_module_base().unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    let before = if tfc > OWNER_CTX_MIN_PLAUSIBLE_PTR && tfc < OWNER_CTX_MAX_PLAUSIBLE_PTR {
        unsafe { safe_read_i32(tfc + TFC_REGULATION_VERSION_148_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    let orig = TITLE_FLOW_CONTEXT_RECORD_REGULATION_ORIG.load(Ordering::SeqCst);
    if orig != TITLE_OWNER_SCAN_START_ADDRESS && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(orig) };
        unsafe { f(tfc) };
    }
    let after_orig = if tfc > OWNER_CTX_MIN_PLAUSIBLE_PTR && tfc < OWNER_CTX_MAX_PLAUSIBLE_PTR {
        unsafe { safe_read_i32(tfc + TFC_REGULATION_VERSION_148_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    let reg_manager = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GLOBAL_CS_REGULATION_MANAGER_RVA,
            "GLOBAL_CS_REGULATION_MANAGER_RVA",
        ))
    }
    .unwrap_or(0);
    let manager44 = if reg_manager > OWNER_CTX_MIN_PLAUSIBLE_PTR
        && reg_manager < OWNER_CTX_MAX_PLAUSIBLE_PTR
    {
        unsafe { safe_read_i32(reg_manager + REGULATION_MANAGER_VERSION_44_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    if tfc > OWNER_CTX_MIN_PLAUSIBLE_PTR
        && tfc < OWNER_CTX_MAX_PLAUSIBLE_PTR
        && manager44 > 0
        && after_orig < manager44
    {
        unsafe {
            ((tfc + TFC_REGULATION_VERSION_148_OFFSET) as *mut i32).write_volatile(manager44)
        };
        TITLE_FLOW_CONTEXT_RECORD_REGULATION_FIXUPS
            .fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    let after_fix = if tfc > OWNER_CTX_MIN_PLAUSIBLE_PTR && tfc < OWNER_CTX_MAX_PLAUSIBLE_PTR {
        unsafe { safe_read_i32(tfc + TFC_REGULATION_VERSION_148_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    append_autoload_debug(format_args!(
        "title-flow-context-record-fix: tfc=0x{tfc:x} before={before} after_orig={after_orig} after_fix={after_fix} manager44={manager44}"
    ));
}

pub(crate) fn install_title_flow_context_record_regulation_fix_hook() {
    if TITLE_FLOW_CONTEXT_RECORD_REGULATION_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "title-flow-context-record-fix: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(TITLE_FLOW_CONTEXT_RECORD_REGULATION_VERSION_RVA as u32)
    else {
        append_autoload_debug(format_args!(
            "title-flow-context-record-fix: failed to resolve record rva 0x{TITLE_FLOW_CONTEXT_RECORD_REGULATION_VERSION_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            title_flow_context_record_regulation_fix_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            TITLE_FLOW_CONTEXT_RECORD_REGULATION_ORIG
                .store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "title-flow-context-record-fix: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    TITLE_FLOW_CONTEXT_RECORD_REGULATION_INSTALLED.store(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "title-flow-context-record-fix: hooked native record helper 0x{addr:x}"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "title-flow-context-record-fix: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "title-flow-context-record-fix: MhHook::new failed: {status:?}"
        )),
    }
}

pub(crate) fn install_title_scaleform_bind_observer_hook() {
    if TITLE_SCALEFORM_BIND_OBSERVER_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "title-cover-part-b: bind observer MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(TITLE_SCALEFORM_BIND_OBSERVER_RVA as u32) else {
        append_autoload_debug(format_args!(
            "title-cover-part-b: failed to resolve Scaleform bind observer rva 0x{TITLE_SCALEFORM_BIND_OBSERVER_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            title_scaleform_bind_observer_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            TITLE_SCALEFORM_BIND_OBSERVER_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "title-cover-part-b: queue_enable bind observer failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    TITLE_SCALEFORM_BIND_OBSERVER_INSTALLED.store(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "title-cover-part-b: hooked passive Scaleform bind observer 0x{addr:x}; no product bind calls added"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "title-cover-part-b: bind observer MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "title-cover-part-b: MhHook::new bind observer failed: {status:?}"
        )),
    }
}

pub(crate) unsafe extern "system" fn title_native_menu_visual_window_fadein_hook(
    window: usize,
    param_2: usize,
    param_3: usize,
    param_4: usize,
) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = TITLE_NATIVE_MENU_VISUAL_RENDER_SUPPRESS_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let native_fadein: unsafe extern "system" fn(usize, usize, usize, usize) =
            unsafe { std::mem::transmute(orig) };
        unsafe { native_fadein(window, param_2, param_3, param_4) };
    }

    let caller_rva = trace_first_game_caller_rva();
    // Do not gate on the caller RVA here: MinHook/trampoline unwinding can hide the direct
    // MenuWindowJob::Run return address. The preserved native window pointer is the stronger RAM
    // identity oracle, and the caller RVA remains telemetry only.
    let native_job = TITLE_NATIVE_MENU_VISUAL_NATIVE_JOB.load(Ordering::SeqCst);
    let mut native_window = TITLE_NATIVE_MENU_VISUAL_NATIVE_WINDOW.load(Ordering::SeqCst);
    if native_window == null && native_job != null {
        native_window = unsafe { safe_read_usize(native_job + 0x130) }.unwrap_or(null);
        TITLE_NATIVE_MENU_VISUAL_NATIVE_WINDOW.store(native_window, Ordering::SeqCst);
    }
    if native_window == null || window != native_window {
        return;
    }

    let Some(menu_id) = (unsafe { safe_read_u16(window + 0x180) }) else {
        return;
    };
    if menu_id >= 0x47 {
        return;
    }
    let base = game_module_base().unwrap_or(null);
    let cs_menu_man = if base != null {
        unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                CS_MENU_MAN_GLOBAL_RVA,
                "CS_MENU_MAN_GLOBAL_RVA",
            ))
        }
        .unwrap_or(null)
    } else {
        null
    };
    if cs_menu_man == null {
        return;
    }
    let flags_addr = cs_menu_man + 0x90 + menu_id as usize;
    let Some(flags_before) = (unsafe { safe_read_u8(flags_addr) }) else {
        return;
    };
    let flags_after = flags_before & !TITLE_NATIVE_MENU_VISUAL_VISIBLE_FLAGS_MASK;
    if flags_after == flags_before {
        return;
    }
    unsafe { (flags_addr as *mut u8).write_volatile(flags_after) };
    TITLE_NATIVE_MENU_VISUAL_RENDER_SUPPRESSED_WINDOWS
        .fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_RENDER_LAST_WINDOW.store(window, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_RENDER_LAST_FLAGS_BEFORE
        .store(flags_before as usize, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_RENDER_LAST_FLAGS_AFTER.store(flags_after as usize, Ordering::SeqCst);
    TITLE_NATIVE_MENU_VISUAL_RENDER_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "title-cover-part-a: render-suppressed preserved native {TITLE_NATIVE_MENU_VISUAL_NAME} window=0x{window:x} menu_id={menu_id} flags 0x{flags_before:02x}->0x{flags_after:02x} via CSMenuMan+0x90 caller_rva=0x{caller_rva:x}"
    ));
}

/// Bound for [`scene_obj_name`]. The longest path this file matches on is
/// `ProfileList/ItemList/ItemList/ItemList` at 38 bytes, so 255 is generous for a Scaleform node
/// path and small enough that a junk pointer into a mapped region cannot hand back a long run of
/// garbage.
const MAX_SCENE_OBJ_NAME_LEN: usize = 255;

/// Read a Scaleform scene-object name that the game handed us, without trusting the pointer.
///
/// Every `name_ptr` here is a detour argument. `CStr::from_ptr` on a non-null garbage pointer
/// crashes in `strlen` (two testers' games on 2026-08-23), and a null check does not catch it;
/// `safe_read_cstr` reads through `ReadProcessMemory` and fails closed.
fn scene_obj_name(name_ptr: usize) -> Option<Vec<u8>> {
    unsafe { er_game_base::mem::safe_read_cstr(name_ptr, MAX_SCENE_OBJ_NAME_LEN) }
}

pub(crate) unsafe fn title_child_name_matches(name_ptr: usize) -> bool {
    let Some(bytes) = scene_obj_name(name_ptr) else {
        return false;
    };
    let Ok(name) = std::str::from_utf8(&bytes) else {
        return false;
    };
    matches!(
        name,
        "PressStart"
            | "StaticSystemText_101000"
            | "PRESS BUTTON"
            // The legal footer. The binder gets a path relative to the proxy asked: `TitleTopDialog`'s
            // initializer asks dialog+0xa48 for the bare `PressStart` (2.7.2.0 0x1409a98c5) but asks
            // the parent root for `Top/CopyrightText` (0x1409a9d5c and 0x1409a9dca, both
            // `lea r8, [0x142b2b698]`). The bare `CopyrightText` (its name in `05_000_title.gfx`)
            // never matched an argument: run br-20260913-143409-05ec left the footer on screen.
            | "Top/CopyrightText"
            | "CopyrightText"
            | "ProgressInfo"
            | "Install_ProgressInfo"
            | "StaticSystemText_100100"
            | "Info"
    )
}

pub(crate) unsafe fn title_profile_list_container_matches(name_ptr: usize) -> bool {
    scene_obj_name(name_ptr).as_deref() == Some(b"ProfileList/ItemList/ItemList/ItemList")
}

pub(crate) fn record_title_text_gfx_value(value: usize) {
    if value == 0 || value == TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    for slot in TITLE_TEXT_GFX_VALUES.iter() {
        if slot.load(Ordering::SeqCst) == value {
            return;
        }
    }
    for slot in TITLE_TEXT_GFX_VALUES.iter() {
        if slot
            .compare_exchange(
                TITLE_OWNER_SCAN_START_ADDRESS,
                value,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
        {
            TITLE_TEXT_GFX_VALUE_COUNT.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
            return;
        }
    }
}

unsafe fn er_char_stats_field_name_matches(name_ptr: usize) -> bool {
    scene_obj_name(name_ptr).as_deref() == Some(b"ErCharStats")
}

/// Read the name a [`title_scene_obj_proxy_named_child_bind_hook`] call is binding.
///
/// The constructor is handed an object, not a `char*`, and resolves the text itself before passing
/// it on: `p = *(name + 0x38); text = p ? p + 0x10 : name`. 1.16.2 `FUN_140d7f9d0` then runs
/// `strchr(text, '/')` on the result, which proves `text` is the `NUL`-terminated path. Without
/// the indirection this would read a string header, not a name.
fn scene_obj_bound_name_ptr(name_obj: usize) -> usize {
    if name_obj == 0 {
        return 0;
    }
    match unsafe { safe_read_usize(name_obj + SCENE_OBJ_NAME_INDIRECT_38_OFFSET) } {
        Some(indirect) if indirect != 0 => indirect + SCENE_OBJ_NAME_INDIRECT_TEXT_10_OFFSET,
        _ => name_obj,
    }
}

/// Post-bind work this detour refused because the thread was already inside it.
static NAMED_CHILD_BIND_REENTRIES: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Held while this thread is inside the detour's post-bind work. That work resolves proxies of
    /// its own (`push_stats_text_on_resolved_field` asks for a field by name), every resolve reaches
    /// this same constructor, and a name that matches twice would recurse without a bound. The
    /// constructor is reached by paths this crate does not own, so the guard lives here.
    static NAMED_CHILD_BIND_LATCH: ReentryLatch = const { ReentryLatch::new() };
}

/// Observe a named-child bind at `CS::SceneObjProxy::SceneObjProxy`, the fixed-arity constructor.
///
/// # Why not at the binder
///
/// `SceneObjProxy::assignComponentWithName` (2.7.2.0 `0x14074b5f0`) is variadic: its fourth
/// parameter is a `va_list`, its prologue homes `r8` and `r9`, and it reads format arguments from
/// `[rsp+0x28]` onward. A fixed-arity detour there drops them; `CS::EquipDialog`'s layout loop
/// (2.7.2.0 `0x1408dcaf3`, `"ItemList/BackItemList/Item_%d_%d"`) then binds nothing and never
/// hides the grid's surplus cells. The binder has 1297 references, so no forwarded arity is
/// provable. The constructor takes four arguments, no varargs, is reached only through 2.7.2.0
/// `0x14074bec0`, and receives the name already formatted.
pub(crate) unsafe extern "system" fn title_scene_obj_proxy_named_child_bind_hook(
    out_proxy: usize,
    parent: usize,
    name_obj: usize,
    arg4: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_ORIG.load(Ordering::SeqCst);
    if orig == null || orig == HOOK_ORIGINAL_UNSET {
        return out_proxy;
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    let ret = unsafe { f(out_proxy, parent, name_obj, arg4) };
    let Some(_reentry) = ReentryLatch::enter(&NAMED_CHILD_BIND_LATCH, &NAMED_CHILD_BIND_REENTRIES)
    else {
        return ret;
    };
    let name_ptr = scene_obj_bound_name_ptr(name_obj);
    if unsafe { er_char_stats_field_name_matches(name_ptr) } {
        let base = game_module_base().unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
        if base != TITLE_OWNER_SCAN_START_ADDRESS && stats_panel_enabled() {
            let cache_loaded = unsafe { ensure_profile_slot_stats_cached(base) };
            let attrs = profile_slot_attributes(0).or_else(|| {
                if cache_loaded {
                    None
                } else {
                    build_loaded_char_attributes()
                }
            });
            if let Some(attrs) = attrs {
                let stats = build_stats_compact_html_utf16(&attrs);
                let pushed = unsafe {
                    push_stats_text_on_resolved_field(base, out_proxy, "ErCharStats", &stats)
                };
                let seen = PROFILE_STATS_ROW_POPULATES.fetch_add(1, Ordering::SeqCst) + 1;
                if pushed {
                    let subs = PROFILE_STATS_SETTEXT_SUBS.fetch_add(1, Ordering::SeqCst) + 1;
                    if subs <= 4 {
                        append_autoload_debug(format_args!(
                            "stats-text: pushed binder ErCharStats slot=0 on field=0x{out_proxy:x} parent=0x{parent:x} (row_triggers={seen} subs={subs})"
                        ));
                    }
                } else {
                    let fails = PROFILE_STATS_PUSH_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
                    if fails <= 4 {
                        append_autoload_debug(format_args!(
                            "stats-text: binder ErCharStats push REJECTED field=0x{out_proxy:x} parent=0x{parent:x} (fails={fails})"
                        ));
                    }
                }
            }
        }
    }
    // Per-slot stats for native ProfileSelect rows are pushed from `profile_row_populate_hook`
    // (FUN_140876c80 carries the slot index); the binder fallback above covers surfaces that bind
    // ErCharStats without that populate path.
    if unsafe { title_profile_list_container_matches(name_ptr) } {
        TITLE_PROFILE_FACE_BIND_HITS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        TITLE_PROFILE_FACE_LAST_PROXY.store(out_proxy, Ordering::SeqCst);
        TITLE_PROFILE_FACE_LAST_VALUE.store(out_proxy, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "title-cover-part-b: recorded ProfileSelect container receiver=out_proxy name='ProfileList/ItemList/ItemList/ItemList' proxy=0x{out_proxy:x} parent=0x{parent:x} ret=0x{ret:x}"
        ));
    }
    if unsafe { title_child_name_matches(name_ptr) } {
        let context = unsafe { safe_read_usize(out_proxy + SCENE_OBJ_PROXY_CONTEXT_20_OFFSET) }
            .unwrap_or(null);
        let value = out_proxy + 0x18;
        TITLE_PRESS_START_BIND_HITS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        TITLE_PRESS_START_BIND_LAST_PARENT.store(parent, Ordering::SeqCst);
        TITLE_PRESS_START_BIND_LAST_OUT.store(out_proxy, Ordering::SeqCst);
        TITLE_PRESS_START_BIND_LAST_NAME.store(name_ptr, Ordering::SeqCst);
        TITLE_PRESS_START_BIND_LAST_CONTEXT.store(context, Ordering::SeqCst);
        TITLE_PRESS_START_GFX_VALUE.store(value, Ordering::SeqCst);
        record_title_text_gfx_value(value);
        // Hide only while the cover is drawing: an ungated hide kept blanking `PressStart` on every
        // title rebuild after the cover stopped. See `title_visual_suppression_active`.
        if er_telemetry_core::counters::title_visual_suppression_active()
            && let Some(set_visible_addr) = crate::gated_game_fn(
                TITLE_PRESS_START_SET_VISIBLE_RVA,
                "TITLE_PRESS_START_SET_VISIBLE_RVA",
            )
        {
            let set_visible: unsafe extern "system" fn(usize, u8) =
                unsafe { std::mem::transmute(set_visible_addr) };
            unsafe { set_visible(out_proxy, 0) };
            let calls = TITLE_PRESS_START_BIND_HIDE_CALLS
                .fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
                + OWN_STEPPER_CALL_INC;
            if calls <= 8 {
                let name = scene_obj_name(name_ptr)
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .unwrap_or_default();
                append_autoload_debug(format_args!(
                    "title-cover-part-a: named-child bind hid {name} out_proxy=0x{out_proxy:x} parent=0x{parent:x} context=0x{context:x} value=0x{value:x} calls={calls}"
                ));
            }
        }
    }
    ret
}

pub(crate) fn install_title_scene_obj_proxy_named_child_bind_hook() {
    // One claim, not a check-then-act read of the success latch -- two install threads own this
    // (see `TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_CLAIMED` for the measured race).
    if TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_CLAIMED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "title-cover-part-a: named-child bind MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(SCENE_OBJ_PROXY_CTOR_NAME_BIND_RVA as u32) else {
        append_autoload_debug(format_args!(
            "title-cover-part-a: failed to resolve named-child bind ctor rva 0x{SCENE_OBJ_PROXY_CTOR_NAME_BIND_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            title_scene_obj_proxy_named_child_bind_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_ORIG
                .store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "title-cover-part-a: queue_enable named-child bind failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_INSTALLED.store(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "title-cover-part-a: hooked named-child SceneObjProxy binder 0x{addr:x}; PressStart/StaticSystemText will be hidden at bind time"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "title-cover-part-a: named-child bind MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "title-cover-part-a: MhHook::new named-child bind failed: {status:?}"
        )),
    }
}

/// The eight attributes of the character in save `slot`, or `None` when the slot is empty or the save
/// is unreadable. This is the per-slot source: the attributes exist in no live
/// struct at ProfileSelect time, so they are read straight from the on-disk `.sl2` (see
/// [`ensure_profile_slot_stats_cached`]).
pub(crate) fn profile_slot_attributes(slot: i32) -> Option<[i32; STATS_ATTR_COUNT]> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let guard = PROFILE_SLOT_STATS_CACHE.lock().ok()?;
    guard
        .as_ref()?
        .get(slot as usize)
        .copied()
        .flatten()
        .map(|s| s.attributes)
}

/// The Rune Level of the character in save `slot`, from the same cached `.sl2` parse the attributes
/// come from.
///
/// The native `Level` field reads the row model's level word (`rowModel + 0x88`). The merged header
/// is a string we compose, and taking the level from the save keeps it and the attribute line on
/// the same decode of the same slot.
pub(crate) fn profile_slot_level(slot: i32) -> Option<i32> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let guard = PROFILE_SLOT_STATS_CACHE.lock().ok()?;
    guard
        .as_ref()?
        .get(slot as usize)
        .copied()
        .flatten()
        .map(|s| s.level)
}

/// The highest weapon upgrade level of the character in save `slot`, from the same cached `.sl2`
/// parse as the attributes and level.
pub(crate) fn profile_slot_weapon_level(slot: i32) -> Option<u8> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let guard = PROFILE_SLOT_STATS_CACHE.lock().ok()?;
    guard
        .as_ref()?
        .get(slot as usize)
        .copied()
        .flatten()?
        .matchmaking_weapon_level
}

/// The merged row header's value bag (see `er_loading_portrait_core::profile_row_label`).
pub(crate) use er_loading_portrait_core::profile_row_label::RowHeaderValues as ProfileRowHeaderValues;

/// The character name of save `slot`, or `None` when the slot is empty or the save is unreadable.
/// Cached from the same `.sl2` read as [`profile_slot_attributes`]. The `PlayerName` field can be
/// live while its native text is absent, so the save name is pushed explicitly.
pub(crate) fn profile_slot_name(slot: i32) -> Option<String> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let guard = PROFILE_SLOT_NAMES_CACHE.lock().ok()?;
    guard.as_ref()?.get(slot as usize)?.clone()
}

static PLAYER_GAME_DATA_NAME_OVERRIDE_BUFFER: std::sync::Mutex<Vec<u16>> =
    std::sync::Mutex::new(Vec::new());

fn loaded_player_game_data_ptr() -> Option<usize> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let gdm = game_data_man_ptr_or_null();
    if gdm == 0 || gdm == null {
        return None;
    }
    let pgd = unsafe { safe_read_usize(gdm + GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET) }?;
    if pgd == 0 || pgd == null {
        return None;
    }
    Some(pgd)
}

fn loaded_char_name_units_from_pgd(pgd: usize) -> Option<([u16; PGD_NAME_LEN_U16], usize)> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if pgd == 0 || pgd == null {
        return None;
    }
    let (units, len) = unsafe { read_utf16_name_units(pgd + PGD_NAME_9C_OFFSET) };
    if len == 0 || utf16_name_empty_like(&units, len) {
        return None;
    }
    Some((units, len))
}

pub(crate) fn build_loaded_char_name() -> Option<String> {
    let pgd = loaded_player_game_data_ptr()?;
    let (units, len) = loaded_char_name_units_from_pgd(pgd)?;
    String::from_utf16(units.get(..len)?)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// The loaded character's Rune Level, read off live `PlayerGameData` -- the same object
/// [`build_loaded_char_name`] takes the name from.
///
/// The title Load Game row describes the current character (`FUN_140952870` builds a transient
/// current-player `MenuSaveDataSummary` for it), which is not necessarily save slot 0, so name and
/// level come from the same object or not at all.
pub(crate) fn build_loaded_char_level() -> Option<i32> {
    let pgd = loaded_player_game_data_ptr()?;
    unsafe { safe_read_i32(pgd + er_loading_portrait_core::pgd_layout::PGD_LEVEL_68_OFFSET) }
}

/// The loaded character's highest weapon upgrade level, off the same live `PlayerGameData` the name
/// and level come from. Sourced together with them so the row cannot mix characters.
pub(crate) fn build_loaded_char_weapon_level() -> Option<u8> {
    let pgd = loaded_player_game_data_ptr()?;
    let word = unsafe {
        safe_read_i32(
            pgd + er_loading_portrait_core::pgd_layout::PGD_MATCHING_WEAPON_LEVEL_E2_OFFSET,
        )
    }?;
    u8::try_from(word & 0xff).ok()
}

pub(crate) unsafe extern "system" fn player_game_data_name_getter_hook(pgd: usize) -> *const u16 {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = PLAYER_GAME_DATA_NAME_GETTER_ORIG.load(Ordering::SeqCst);
    if orig == null || orig == HOOK_ORIGINAL_UNSET {
        return std::ptr::null();
    }
    let f: unsafe extern "system" fn(usize) -> *const u16 = unsafe { std::mem::transmute(orig) };
    let native = unsafe { f(pgd) };
    if !stats_panel_enabled() || Some(pgd) != loaded_player_game_data_ptr() {
        return native;
    }
    let Some((units, len)) = loaded_char_name_units_from_pgd(pgd) else {
        return native;
    };
    let native_addr = native as usize;
    if native_addr != 0 && native_addr != null {
        let (native_units, native_len) = unsafe { read_utf16_name_units(native_addr) };
        if native_len == len && utf16_names_equal(&native_units, &units, len) {
            return native;
        }
    }
    let Ok(mut buffer) = PLAYER_GAME_DATA_NAME_OVERRIDE_BUFFER.lock() else {
        return native;
    };
    buffer.clear();
    buffer.extend_from_slice(units.get(..len).unwrap_or(&[]));
    buffer.push(0);
    let override_ptr = buffer.as_ptr();
    if PLAYER_GAME_DATA_NAME_GETTER_OVERRIDE_LOGGED
        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        let raw = String::from_utf16(units.get(..len).unwrap_or(&[])).unwrap_or_default();
        let native_preview = if native_addr != 0 && native_addr != null {
            let (native_units, native_len) = unsafe { read_utf16_name_units(native_addr) };
            String::from_utf16(native_units.get(..native_len).unwrap_or(&[])).unwrap_or_default()
        } else {
            String::new()
        };
        let caller_rva = trace_first_game_caller_rva();
        append_autoload_debug(format_args!(
            "stats-text: main-player name getter override native='{native_preview}' raw='{raw}' pgd=0x{pgd:x} caller_rva=0x{caller_rva:x}"
        ));
    }
    override_ptr
}

fn nul_terminated_utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(core::iter::once(0)).collect()
}

fn profile_editor_live_layout() -> Option<er_gfx::profile_05_010_layout::Profile05_010Layout> {
    let dir = std::env::var_os("ER_PROFILE_05_010_EDITOR_DIR")?;
    if dir.is_empty() {
        return None;
    }
    let text = std::fs::read_to_string(
        std::path::PathBuf::from(dir).join(er_gfx::profile_05_010_protocol::CONTROL_FILE_NAME),
    )
    .ok()?;
    let command = er_gfx::profile_05_010_protocol::ProfileEditorCommand::parse(&text).ok()?;
    if command.render_mode != er_gfx::profile_05_010_protocol::RenderMode::LiveRuntime {
        return None;
    }
    Some(command.layout)
}

/// Cap a live-edited `font_height` at whatever the field's baked box can actually render.
///
/// `font_height` hot-reloads (it is the `<font size>` on the pushed text), but the box comes from
/// the movie and changes only when the asset is rebuilt and the screen reopened. The ceiling is the
/// inverse of the schema floor's line-box arithmetic: 25 for the 40 px fields, 26 for ErCharStats
/// at 42 px. The editor still stores the larger value; it takes effect with the rebuilt movie.
fn clamp_live_font_height_to_baked_box(field_name: &str, requested: i32) -> i32 {
    let shipped = er_gfx::profile_05_010_layout::shipped();
    let Some(baked) = shipped.fields.get(field_name) else {
        return requested;
    };
    let ceiling = er_gfx::profile_05_010_layout::max_font_height_px(baked.clip_height);
    if ceiling <= 0 || requested <= ceiling {
        return requested;
    }
    if PROFILE_LIVE_FONT_CLAMP_LOGGED
        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        append_autoload_debug(format_args!(
            "stats-text: live font_height {requested} for {field_name} exceeds what its baked {}px box can render; clamped to {ceiling}. Rebuild the asset and reopen the screen to use the larger size.",
            baked.clip_height
        ));
    }
    ceiling
}

/// One-shot latch so the clamp above logs once rather than once per SetText.
static PROFILE_LIVE_FONT_CLAMP_LOGGED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn profile_editor_live_text_for_field<'a>(
    field_name_nul: &str,
    text: &'a [u16],
) -> std::borrow::Cow<'a, [u16]> {
    if text.len() == 1 && text[0] == 0 {
        return std::borrow::Cow::Borrowed(text);
    }
    let field_name = field_name_nul.strip_suffix('\0').unwrap_or(field_name_nul);
    let Some(layout) = profile_editor_live_layout() else {
        return std::borrow::Cow::Borrowed(text);
    };
    let Some(field) = layout.fields.get(field_name) else {
        return std::borrow::Cow::Borrowed(text);
    };
    let Some(decoded) = decode_scaleform_html_line(text) else {
        return std::borrow::Cow::Borrowed(text);
    };
    let size = clamp_live_font_height_to_baked_box(field_name, field.font_height.max(1));
    let (body, already_html) = scaleform_html_body(&decoded);
    let body = if already_html {
        scaleform_html_size_existing_font_tags(body, size)
    } else {
        format!(
            "<font size=\"{size}\">{}</font>",
            scaleform_html_escape_text(body)
        )
    };
    let wrapped = format!("<p align=\"{}\">{body}</p>", field.align.as_str());
    std::borrow::Cow::Owned(wrapped.encode_utf16().chain(core::iter::once(0)).collect())
}

fn scaleform_html_size_existing_font_tags(body: &str, size: i32) -> String {
    let mut out = String::with_capacity(body.len() + 32);
    let mut rest = body;
    while let Some(idx) = rest.find("<font") {
        out.push_str(&rest[..idx]);
        rest = &rest[idx..];
        let Some(end) = rest.find('>') else {
            out.push_str(rest);
            return out;
        };
        let tag = &rest[..=end];
        if tag.contains(" size=") {
            out.push_str(tag);
        } else {
            out.push_str("<font size=\"");
            out.push_str(&size.to_string());
            out.push('"');
            out.push_str(&tag[5..]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The stored effective max vitals `[hp, fp, stamina]` of the character in save `slot`, or
/// `None` when the slot is empty or the save is unreadable. Same `.sl2` source/cache as
/// [`profile_slot_attributes`]; the values are the save's serialized `MaxHealth`/`MaxFP`/
/// `MaxSP` (== runtime `current_max_hp/fp/stamina`, effective incl. talisman/buff mods),
/// read -- never derived -- so the boot loading screen can render the same five-line stats
/// panel as subsequent live loads.
pub(crate) fn profile_slot_vitals(slot: i32) -> Option<[u32; 3]> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let guard = PROFILE_SLOT_STATS_CACHE.lock().ok()?;
    let stats = guard.as_ref()?.get(slot as usize).copied().flatten()?;
    Some([
        stats.max_hp.max(0) as u32,
        stats.max_fp.max(0) as u32,
        stats.max_stamina.max(0) as u32,
    ])
}

/// Fallback attributes read live from `GameDataMan -> PlayerGameData` -- the currently-loaded
/// character. Used only when the per-slot `.sl2` read fails entirely, so the row still shows real
/// (if not per-slot) values rather than nothing. Returns `None` when no character is loaded.
pub(crate) fn build_loaded_char_attributes() -> Option<[i32; STATS_ATTR_COUNT]> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let gdm = game_data_man_ptr_or_null();
    if gdm == 0 || gdm == null {
        return None;
    }
    let pgd = unsafe { safe_read_usize(gdm + GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET) }?;
    if pgd == 0 || pgd == null {
        return None;
    }
    let mut attrs = [0i32; STATS_ATTR_COUNT];
    for (i, a) in attrs.iter_mut().enumerate() {
        *a = unsafe { safe_read_i32(pgd + PGD_STAT_BASE_3C_OFFSET + i * 4) }.unwrap_or(0);
    }
    Some(attrs)
}

/// Build the ProfileSelect stats line for `attributes[start..end]` as a NUL-terminated UTF-16
/// Scaleform-HTML string for native SetText. Pure formatting ownership lives in `er-loading-portrait-core`;
/// this compatibility name keeps the startup-hook callsite stable.
pub(crate) use er_loading_portrait_core::build_title_stats_compact_html_utf16 as build_stats_compact_html_utf16;

fn decode_scaleform_html_line(line: &[u16]) -> Option<String> {
    let body = line.strip_suffix(&[0]).unwrap_or(line);
    if body.is_empty() {
        return None;
    }
    String::from_utf16(body).ok().filter(|s| !s.is_empty())
}

fn scaleform_html_body(line: &str) -> (&str, bool) {
    if let Some(rest) = line.strip_prefix("<p align=\"")
        && let Some((_align, body)) = rest.split_once("\">")
        && let Some(body) = body.strip_suffix("</p>")
    {
        return (body, true);
    }
    (line, false)
}

fn scaleform_html_escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn merge_scaleform_html_utf16_lines(first: &[u16], second: &[u16]) -> Vec<u16> {
    let Some(first) = decode_scaleform_html_line(first) else {
        return second.to_vec();
    };
    let Some(second) = decode_scaleform_html_line(second) else {
        return first.encode_utf16().chain(core::iter::once(0)).collect();
    };
    let (first, _) = scaleform_html_body(&first);
    let (second, _) = scaleform_html_body(&second);
    let merged = format!(
        "<p align=\"left\">{first} <font size=\"16\" color=\"#8f887a\">/</font> {second}</p>"
    );
    merged.encode_utf16().chain(core::iter::once(0)).collect()
}

#[allow(dead_code)] // Retained: Block (<br>) layout variant of the live inline merge; the two Scaleform-HTML shapes are kept side by side.
fn merge_scaleform_html_utf16_block(first: &[u16], second: &[u16]) -> Vec<u16> {
    let Some(first) = decode_scaleform_html_line(first) else {
        return second.to_vec();
    };
    let Some(second) = decode_scaleform_html_line(second) else {
        return first.encode_utf16().chain(core::iter::once(0)).collect();
    };
    let (first, _) = scaleform_html_body(&first);
    let (second, _) = scaleform_html_body(&second);
    let merged = format!("<p align=\"left\">{first}<br>{second}</p>");
    merged.encode_utf16().chain(core::iter::once(0)).collect()
}

/// Profile/save slot count on the ProfileSelect screen.
pub(crate) const PROFILE_SLOT_COUNT: i32 = 10;

/// Per-slot stats cache (the 8 attributes + stored max vitals), parsed once from the live
/// `.sl2`, indexed by save slot (0-9). A per-slot `None` means an empty slot; the outer
/// `Option` is the "have we tried to load it yet?" latch.
pub(crate) static PROFILE_SLOT_STATS_CACHE: std::sync::Mutex<
    Option<[Option<er_save_loader::stats::SlotStats>; 10]>,
> = std::sync::Mutex::new(None);

pub(crate) static PROFILE_SLOT_NAMES_CACHE: std::sync::Mutex<Option<[Option<String>; 10]>> =
    std::sync::Mutex::new(None);

/// Per-slot saved map (`USER_DATA00N + 0x04`), from the same `.sl2` parse as the names and stats.
///
/// This is the only field a character body and its `ProfileSummary` record share, which makes it the
/// one way to ask whether the record on screen belongs to the character it is drawn beside. See
/// [`profile_slot_location_is_this_characters`].
pub(crate) static PROFILE_SLOT_SAVED_MAP_CACHE: std::sync::Mutex<Option<[Option<i32>; 10]>> =
    std::sync::Mutex::new(None);

/// The saved map of the character in save `slot`, or `None` when the slot is empty or unread.
pub(crate) fn profile_slot_saved_map(slot: i32) -> Option<i32> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let guard = PROFILE_SLOT_SAVED_MAP_CACHE.lock().ok()?;
    guard.as_ref()?.get(slot as usize).copied().flatten()
}

/// Per-slot `PlaceName` id resolved from the save itself -- the slot's own record when it describes
/// that slot's body, else the id the save pairs with that body's map in a record that is consistent
/// (`er_save_loader::profile_summary::slot_place_name_ids`).
pub(crate) static PROFILE_SLOT_PLACE_NAME_CACHE: std::sync::Mutex<Option<[Option<u32>; 10]>> =
    std::sync::Mutex::new(None);

/// The resolved `PlaceName` id for save `slot`, or `None` when the save cannot evidence one.
pub(crate) fn profile_slot_place_name_id(slot: i32) -> Option<u32> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let from_save = PROFILE_SLOT_PLACE_NAME_CACHE
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref()?.get(slot as usize).copied().flatten());
    if from_save.is_some() {
        return from_save;
    }
    // Third tier: the save's own record and a sibling record on the same map both miss for a
    // character alone on their map (run br-20260913-155423-2fe7: the row on 0x15010000 had no
    // donor). The game's param tables key on the map and name it.
    let map = profile_slot_saved_map(slot)?;
    let (id, source) = er_profile_summary_core::map_place_names::place_name_for_map(map)?;
    let hits = PROFILE_ROW_PARAM_PLACE_NAME_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if hits <= 10 || hits.is_power_of_two() {
        append_autoload_debug(format_args!(
            "stats-text: slot {slot} Location sourced from {} -- this save names no record covering body map 0x{map:08x}, and that table pairs it with PlaceName {id} (hits={hits})",
            source.label()
        ));
    }
    Some(id)
}

/// Rows whose `Location` came from the game's param tables because the save could not name the map.
static PROFILE_ROW_PARAM_PLACE_NAME_HITS: AtomicUsize = AtomicUsize::new(0);

/// Point slot `slot`'s live `ProfileSummary` record at `place_name_id` for the duration of one native
/// row populate, returning the id it displaced.
///
/// The row's `Location` string is built by the game from this one `u32` (`FUN_140876760` loads
/// `record[0x34]` into the row-model builder, which formats it through
/// `MsgRepository::GetAndFormat(id, "PlaceName", "PN")`), so lending the field our resolved id makes
/// the game's own writer render the right place.
///
/// # Safety
/// Game thread, around a single populate call. Fault-guarded read; the write only happens once the
/// record has been read back successfully.
pub(crate) unsafe fn stage_profile_record_place_name(slot: i32, place_name_id: u32) -> Option<u32> {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return None;
    }
    let summary = unsafe { system_quit_profile_summary_ptr() };
    if summary == TITLE_OWNER_SCAN_START_ADDRESS || summary == 0 {
        return None;
    }
    let field =
        profile_summary_record_address(summary, slot as usize) + PROFILE_SUMMARY_PLACE_NAME_OFFSET;
    let displaced = unsafe { safe_read_i32(field) }? as u32;
    if displaced == place_name_id {
        return None;
    }
    unsafe { core::ptr::write_volatile(field as *mut u32, place_name_id) };
    Some(displaced)
}

/// Hook of the ProfileSelect row-model builder (2.7.2.0 `FUN_140876760(rowModel, slot)`).
///
/// The builder reads `record[0x34]` and the field filler turns it into the row's `Location` string.
/// A slot whose record came from another save is lent the id this save evidences for that body's
/// map for this one call; the record is restored before returning because the save-swap snapshot
/// and portrait identity checks read it. At the populate hook `Location` is already a string.
pub(crate) unsafe extern "system" fn profile_row_model_build_hook(
    row_model: usize,
    slot: i32,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = PROFILE_ROW_MODEL_BUILD_ORIG.load(Ordering::SeqCst);
    if orig == null || orig == HOOK_ORIGINAL_UNSET {
        return row_model;
    }
    let f: unsafe extern "system" fn(usize, i32) -> usize = unsafe { std::mem::transmute(orig) };
    let staged = if stats_panel_enabled()
        && !unsafe { profile_slot_location_is_this_characters(slot) }
        && let Some(id) = profile_slot_place_name_id(slot)
    {
        unsafe { stage_profile_record_place_name(slot, id) }.inspect(|&displaced| {
            let n = PROFILE_ROW_PLACE_NAME_REPAIRS.fetch_add(1, Ordering::SeqCst) + 1;
            if n <= 10 || n.is_power_of_two() {
                append_autoload_debug(format_args!(
                    "stats-text: slot {slot} Location REPAIRED -- its record is another character's (record place {displaced}); lent it PlaceName {id}, which this save pairs with body map 0x{:08x} in a record the game DID write (repairs={n})",
                    profile_slot_saved_map(slot).unwrap_or(0)
                ));
            }
        })
    } else {
        None
    };
    let ret = unsafe { f(row_model, slot) };
    if let Some(displaced) = staged {
        unsafe { restore_profile_record_place_name(slot, displaced) };
    }
    ret
}

/// Give slot `slot`'s record back the `PlaceName` id [`stage_profile_record_place_name`] displaced.
///
/// # Safety
/// Game thread, immediately after the call that borrowed the field.
pub(crate) unsafe fn restore_profile_record_place_name(slot: i32, displaced: u32) {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return;
    }
    let summary = unsafe { system_quit_profile_summary_ptr() };
    if summary == TITLE_OWNER_SCAN_START_ADDRESS || summary == 0 {
        return;
    }
    let field =
        profile_summary_record_address(summary, slot as usize) + PROFILE_SUMMARY_PLACE_NAME_OFFSET;
    unsafe { core::ptr::write_volatile(field as *mut u32, displaced) };
}

/// Does the live `ProfileSummary` record for `slot` describe the character whose body sits in that
/// slot of the save we parsed?
///
/// The row's `Location` is formatted from that record's `PlaceName` id and from nothing else. In a
/// save the game wrote, the record and the body were written together and always agree; in a save
/// assembled by a manager that copies `USER_DATA00N` bodies between files, `USER_DATA010` is left
/// behind and the record describes whoever used to hold the slot (`save-files/100-Lilbro`).
///
/// The comparison uses the live record, not the file's: the game rewrites a slot's record when it
/// saves that character, so after a switch-and-quit the file's copy is the stale one.
///
/// `true` whenever the question cannot be answered (no cached map, no readable summary): hiding a
/// field needs positive evidence.
///
/// # Safety
/// Game thread; every read is fault-guarded.
pub(crate) unsafe fn profile_slot_location_is_this_characters(slot: i32) -> bool {
    if !(0..PROFILE_SLOT_COUNT).contains(&slot) {
        return true;
    }
    // A previewed record whose place name could not be sourced still holds the template character's
    // place but the body's map, so it would pass the comparison below.
    if PROFILE_PREVIEW_PLACE_NAME_UNSOURCED.load(Ordering::SeqCst) & (1usize << slot as usize) != 0
    {
        return false;
    }
    let Some(body_map) = profile_slot_saved_map(slot) else {
        return true;
    };
    let summary = unsafe { system_quit_profile_summary_ptr() };
    if summary == TITLE_OWNER_SCAN_START_ADDRESS || summary == 0 {
        return true;
    }
    let record = profile_summary_record_address(summary, slot as usize);
    let Some(record_map) = (unsafe { safe_read_i32(record + PROFILE_SUMMARY_MAP_OFFSET) }) else {
        return true;
    };
    record_map == body_map
}

/// Rows whose `Location` was withheld because the record behind it names another character.
static PROFILE_ROW_FOREIGN_LOCATION_ROWS: AtomicUsize = AtomicUsize::new(0);

/// Populate the per-slot stats cache from the live save file if not already loaded. Reads the on-disk
/// `.sl2` (the exact file the game loads) via the native save-dir builder path (`own_load_read_sl2_bytes`),
/// then parses each `USER_DATA` slot's `PlayerGameData` attributes with `er_save_loader::stats`. Heavy
/// work (a ~26 MB read + parse) happens at most once per session; subsequent rows hit the cache.
/// Returns whether the cache is loaded (true even if some/all slots are empty).
pub(crate) unsafe fn ensure_profile_slot_stats_cached(base: usize) -> bool {
    {
        let guard = match PROFILE_SLOT_STATS_CACHE.lock() {
            Ok(g) => g,
            Err(poison) => poison.into_inner(),
        };
        if guard.is_some() {
            return true;
        }
    }
    // State 2 is a consumed failure, not "try again next row", and the own-load terminal rejection
    // is checked before the resolver so neither adds to the repeated-rejection count. Cache
    // invalidation may retry an ordinary failure but not the terminal rejection.
    if PROFILE_SLOT_STATS_CACHE_STATE.load(Ordering::SeqCst) == 2
        || crate::own_load_save_rejection_terminal()
    {
        PROFILE_SLOT_STATS_CACHE_STATE.store(2, Ordering::SeqCst);
        return false;
    }
    let Some(sl2) = (unsafe { crate::own_load_read_sl2_bytes(base) }) else {
        PROFILE_SLOT_STATS_CACHE_STATE.store(2, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "stats-text: per-slot cache load FAILED (.sl2 unreadable) -- falling back to loaded character"
        ));
        return false;
    };
    load_profile_slot_caches_from_bytes(&sl2, "live .sl2");
    true
}

/// Fill both per-slot caches from `sl2`, replacing whatever they held.
///
/// The save-file picker already holds the previewed save's bytes, so it reloads from them: a parse
/// instead of another ~26 MB read, and the caches describe the save on screen.
pub(crate) fn load_profile_slot_caches_from_bytes(sl2: &[u8], source: &str) -> usize {
    let all = er_save_loader::stats::all_slot_stats(sl2);
    let mut names = er_save_loader::stats::all_slot_names(sl2);
    for slot in er_save_loader::bnd4::active_character_slots(sl2).unwrap_or_default() {
        if slot.slot < names.len() && names[slot.slot].is_none() {
            names[slot.slot] = Some(slot.name);
        }
    }
    // The map is the only field a body and its ProfileSummary record share.
    let maps: [Option<i32>; 10] = core::array::from_fn(|slot| {
        er_save_loader::bnd4::slot_body(sl2, slot)
            .ok()
            .and_then(er_save_loader::bnd4::slot_saved_map)
    });
    let place_names = er_save_loader::profile_summary::slot_place_name_ids(sl2);
    let decoded = all.iter().flatten().count();
    let named = names.iter().flatten().count();
    // Rows that will render a header with no attribute line; taken before `names` moves into the
    // cache so the report can name the character.
    let named_without_stats = er_save_loader::stats::named_without_stats_mask(&names, &all);
    let headerless: Vec<String> = (0..PROFILE_SLOT_COUNT as usize)
        .filter(|slot| named_without_stats & (1u32 << slot) != 0)
        .map(|slot| format!("{slot}:{:?}", names[slot].as_deref().unwrap_or("")))
        .collect();
    match PROFILE_SLOT_STATS_CACHE.lock() {
        Ok(mut guard) => *guard = Some(all),
        Err(poison) => *poison.into_inner() = Some(all),
    }
    if let Ok(mut name_guard) = PROFILE_SLOT_NAMES_CACHE.lock() {
        *name_guard = Some(names);
    }
    if let Ok(mut map_guard) = PROFILE_SLOT_SAVED_MAP_CACHE.lock() {
        *map_guard = Some(maps);
    }
    if let Ok(mut place_guard) = PROFILE_SLOT_PLACE_NAME_CACHE.lock() {
        *place_guard = Some(place_names);
    }
    PROFILE_SLOT_STATS_DECODED.store(decoded, Ordering::SeqCst);
    PROFILE_SLOT_NAMES_DECODED.store(named, Ordering::SeqCst);
    PROFILE_SLOT_STATS_NAMED_WITHOUT_STATS_MASK
        .store(named_without_stats as usize, Ordering::SeqCst);
    PROFILE_SLOT_STATS_CACHE_STATE.store(1, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "stats-text: per-slot cache loaded from {source} ({decoded}/10 slots decoded, {named}/10 names decoded, {} bytes)",
        sl2.len()
    ));
    if named_without_stats != 0 {
        append_autoload_debug(format_args!(
            "stats-text: NAMED BUT NOT DECODED mask=0x{named_without_stats:03x} {headerless:?} -- each of those Load Character rows will show its header with NO attribute line and NO WL"
        ));
    }
    decoded
}

#[cfg(feature = "quit-rows")]
/// Drop the per-slot caches so the next row populate re-reads the save that is actually active.
/// Without it, after picking a different save the rows mix two characters: `Location` and level
/// come from the game's row model, name and attributes from these caches.
pub(crate) fn invalidate_profile_slot_caches(reason: &str) {
    let had = match PROFILE_SLOT_STATS_CACHE.lock() {
        Ok(mut guard) => guard.take().is_some(),
        Err(poison) => poison.into_inner().take().is_some(),
    };
    if let Ok(mut name_guard) = PROFILE_SLOT_NAMES_CACHE.lock() {
        *name_guard = None;
    }
    if let Ok(mut map_guard) = PROFILE_SLOT_SAVED_MAP_CACHE.lock() {
        *map_guard = None;
    }
    if let Ok(mut place_guard) = PROFILE_SLOT_PLACE_NAME_CACHE.lock() {
        *place_guard = None;
    }
    PROFILE_SLOT_STATS_DECODED.store(0, Ordering::SeqCst);
    PROFILE_SLOT_NAMES_DECODED.store(0, Ordering::SeqCst);
    PROFILE_SLOT_STATS_NAMED_WITHOUT_STATS_MASK.store(0, Ordering::SeqCst);
    PROFILE_SLOT_STATS_CACHE_STATE.store(0, Ordering::SeqCst);
    if had {
        let n = PROFILE_SLOT_CACHE_INVALIDATIONS.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "stats-text: per-slot cache dropped ({reason}); the next row populate re-reads the active save (invalidations={n})"
        ));
    }
}

// The live-editor steps (font/align HTML wrap, field-target cache) reach this writer through the
// `RowTextHooks` seam this crate installs.
pub(crate) use er_quit_menu_core::scaleform_proxy::push_stats_text_on_row;

/// Push text onto a field proxy that the native named-child binder has already resolved. The caller
/// must not destroy the proxy here; the native binder caller still owns that lifetime.
pub(crate) unsafe fn push_stats_text_on_resolved_field(
    base: usize,
    field_proxy: usize,
    label: &str,
    utf16: &[u16],
) -> bool {
    let settext: unsafe extern "system" fn(usize, usize) = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(PROFILE_SETTEXT_RVA, "PROFILE_SETTEXT_RVA") {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let component_slot = field_proxy + SCENE_OBJ_PROXY_COMPONENT_SLOT_OFFSET;
    let comp = unsafe { safe_read_usize(component_slot) }.unwrap_or(0);
    let comp_vt = if comp != 0 && comp != TITLE_OWNER_SCAN_START_ADDRESS {
        unsafe { safe_read_usize(comp) }.unwrap_or(0)
    } else {
        0
    };
    let slot_fn = if comp_vt != 0 {
        unsafe { safe_read_usize(comp_vt + COMPONENT_GET_VALUE_VTABLE_SLOT_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    // Same hit-vs-miss test as `push_stats_text_on_row`: a proxy whose named-child resolve missed
    // still carries a game-image vtable, so the type word is what says a field is really there.
    let resolved = unsafe {
        safe_read_i32(
            field_proxy
                + SCENE_OBJ_PROXY_EMBEDDED_VALUE_OFFSET
                + CSSCALEFORMVALUE_DATATYPE_20_OFFSET,
        )
    }
    .map(|raw| (raw as u32 & 0x8f) as usize)
    .is_some_and(gfx_value_type_is_resolved);
    if !resolved {
        PROFILE_STATS_PUSH_MISSING_FIELD.fetch_add(1, Ordering::SeqCst);
        return false;
    }
    if comp_vt != 0
        && vtable_in_game_image(comp_vt, base)
        && vtable_in_game_image(slot_fn, base)
        && !dispatch_target_is_purecall(slot_fn, base)
    {
        let live_text = profile_editor_live_text_for_field(label, utf16);
        unsafe { settext(component_slot, live_text.as_ref().as_ptr() as usize) };
        crate::startup_hooks::remember_profile_editor_field_target(
            label,
            comp,
            utf16,
            "resolved-field-settext",
        );
        true
    } else {
        let skips = PROFILE_STATS_PUSH_STALE_SKIPS.fetch_add(1, Ordering::SeqCst) + 1;
        PROFILE_STATS_PUSH_STALE_LAST_COMP.store(comp, Ordering::SeqCst);
        PROFILE_STATS_PUSH_STALE_LAST_VT.store(comp_vt, Ordering::SeqCst);
        if skips <= 8 {
            append_autoload_debug(format_args!(
                "stats-text: {label} resolved-field push SKIPPED fail-closed: component NOT live -- comp=0x{comp:x} vt=0x{comp_vt:x} slot_fn=0x{slot_fn:x} field=0x{field_proxy:x} (skips={skips})"
            ));
        }
        false
    }
}

pub(crate) use er_quit_menu_core::profile_row_chrome::{
    RowSlotFieldVisibility, apply_row_slot_info_visibility, row_is_stats_panel_template,
};

// Shared with the System>Quit save picker: both write the same two row-model fields in the same
// chained populate call, so one stage/restore pair keeps their unwinds consistent.
pub(crate) use er_loading_portrait_core::profile_row_model::{
    restore_row_model_location, restore_row_model_player_name, stage_row_model_location,
    stage_row_model_player_name,
};

/// The stats line for the title Load Game row: save slot 0, or the loaded character when the
/// per-slot read failed.
unsafe fn title_load_row_stats_text() -> Option<Vec<u16>> {
    let base = game_module_base().ok()?;
    let cache_loaded = unsafe { ensure_profile_slot_stats_cached(base) };
    let attrs = profile_slot_attributes(0).or_else(|| {
        if cache_loaded {
            None
        } else {
            build_loaded_char_attributes()
        }
    })?;
    Some(build_stats_compact_html_utf16(&attrs))
}

thread_local! {
    /// Non-zero while this thread is inside the current-player summary builder
    /// (`PROFILE_CURRENT_ROW_POPULATE_RVA`), which calls the per-slot row populate we also hook.
    ///
    /// The slot index cannot say whose character a row is: the builder composes its transient
    /// summary as 1.16.2 `FUN_1408759e0(summary, 0, &name, pgd->level)`, so the per-slot hook sees
    /// `rowModel + 0x8 == 0` for both that row and save slot 0's real row. Per-thread because the
    /// row populate is also called from other threads' menu work.
    static IN_CURRENT_PLAYER_ROW_BUILD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Is the row being populated right now the transient current-player summary rather than a save slot?
fn building_current_player_row() -> bool {
    IN_CURRENT_PLAYER_ROW_BUILD
        .try_with(|depth| depth.get() != 0)
        .unwrap_or(false)
}

pub(crate) unsafe extern "system" fn profile_current_row_populate_hook(
    param_1: usize,
    row_proxy: usize,
) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = PROFILE_CURRENT_ROW_POPULATE_ORIG.load(Ordering::SeqCst);
    if orig == null || orig == HOOK_ORIGINAL_UNSET {
        return;
    }
    let f: unsafe extern "system" fn(usize, usize) = unsafe { std::mem::transmute(orig) };
    // Marked across the original because the per-slot row populate runs inside it (the 1.16.2
    // builder ended `SceneObjProxy(&local_188, param_2); FUN_1408757e0(local_128, pSVar3);`).
    let _ = IN_CURRENT_PLAYER_ROW_BUILD.try_with(|depth| depth.set(depth.get() + 1));
    unsafe { f(param_1, row_proxy) };
    let _ = IN_CURRENT_PLAYER_ROW_BUILD.try_with(|depth| depth.set(depth.get().saturating_sub(1)));
    if !stats_panel_enabled() || row_proxy == 0 || row_proxy == null {
        return;
    }
    let Ok(base) = game_module_base() else {
        return;
    };
    // The System>Quit `GameEnd` panel uses the same current-player summary builder; it is not ours
    // to draw.
    if !unsafe { row_is_stats_panel_template(base, row_proxy) } {
        return;
    }
    let Some(stats) = (unsafe { title_load_row_stats_text() }) else {
        return;
    };
    let cache_loaded = unsafe { ensure_profile_slot_stats_cached(base) };
    // Name, level and weapon level come from one character: live PGD for the current player, or
    // slot 0 of the cache when there is no live PGD or a foreign save is previewed (the rows then
    // describe that save).
    #[cfg(feature = "quit-rows")]
    let foreign_preview = crate::startup_hooks::system_quit_foreign_preview_active();
    #[cfg(not(feature = "quit-rows"))]
    let foreign_preview = false;
    let identity = match build_loaded_char_name() {
        Some(name) if !foreign_preview => Some((
            name,
            build_loaded_char_level(),
            build_loaded_char_weapon_level(),
        )),
        _ if cache_loaded => profile_slot_name(0)
            .map(|name| (name, profile_slot_level(0), profile_slot_weapon_level(0))),
        _ => None,
    };
    if let Some((name, level, weapon_level)) = identity {
        // Merged row header, second populate path: this hook draws the title Load Game / current
        // ProfileSelect row (telemetry: the row-model path logged zero PlayerName stagings, this one
        // thousands), so it must compose the same header as the per-slot path.
        let mut values = ProfileRowHeaderValues::from_name(name);
        if let Some(level) = level {
            values = values.with_rune_level(level);
        }
        if let Some(wl) = weapon_level {
            values = values.with_weapon_level(i32::from(wl));
        }
        let header = er_loading_portrait_core::profile_row_label::row_header_label(&values);
        let merged = values.rune_level.is_some();
        let header_utf16 = nul_terminated_utf16(&header);
        PROFILE_PLAYER_NAME_PUSH_ATTEMPTS.fetch_add(1, Ordering::SeqCst);
        let pushed =
            unsafe { push_stats_text_on_row(base, row_proxy, "PlayerName\0", &header_utf16) };
        if pushed {
            let subs = PROFILE_PLAYER_NAME_SETTEXT_SUBS.fetch_add(1, Ordering::SeqCst) + 1;
            // Hide the separate caption/value only when the header carries the level, or the
            // level would vanish from the row.
            let (hidden, shown) = if merged {
                unsafe {
                    apply_row_slot_info_visibility(
                        base,
                        row_proxy,
                        RowSlotFieldVisibility::NATIVE_MERGED,
                    )
                }
            } else {
                (0, 0)
            };
            // Fires every frame the row is on screen, so throttled. `hidden` is the effect (caption
            // and value went away); `hidden=0` with `merged=true` means "Level N" is still shown.
            if subs <= 4 || subs.is_power_of_two() {
                append_autoload_debug(format_args!(
                    "stats-text: pushed title-load PlayerName header='{header}' merged={merged} hidden={hidden} shown={shown} on row=0x{row_proxy:x} (subs={subs})"
                ));
            }
        } else {
            PROFILE_PLAYER_NAME_PUSH_FAILURES.fetch_add(1, Ordering::SeqCst);
        }
    }
    let blank = [0u16];
    let _ = unsafe { push_stats_text_on_row(base, row_proxy, "ErStats\0", &blank) };
    let pushed = unsafe { push_stats_text_on_row(base, row_proxy, "ErCharStats\0", &stats) };
    let seen = PROFILE_STATS_ROW_POPULATES.fetch_add(1, Ordering::SeqCst) + 1;
    if pushed {
        let subs = PROFILE_STATS_SETTEXT_SUBS.fetch_add(1, Ordering::SeqCst) + 1;
        if subs <= 4 {
            append_autoload_debug(format_args!(
                "stats-text: pushed title-load ErCharStats slot=0 on row=0x{row_proxy:x} (row_triggers={seen} subs={subs})"
            ));
        }
    } else {
        let fails = PROFILE_STATS_PUSH_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
        if fails <= 4 {
            append_autoload_debug(format_args!(
                "stats-text: title-load ErCharStats push REJECTED row=0x{row_proxy:x} (fails={fails})"
            ));
        }
    }
    unsafe {
        crate::startup_hooks::profile_editor_runtime_tick(
            base,
            row_proxy,
            0,
            0,
            "title-load-current-row",
        )
    };
}

/// Rows the per-row path composed a merged header for. Local to the log throttle; the product
/// oracle is the `hidden`/`shown` pair on the line itself, not this count.
static PROFILE_ROW_MERGED_HEADER_ROWS: AtomicUsize = AtomicUsize::new(0);
static PROFILE_DRIVE_NATIVE_CURSOR_APPLIES: AtomicUsize = AtomicUsize::new(0);
static PROFILE_DRIVE_NATIVE_CURSOR_FAILURES: AtomicUsize = AtomicUsize::new(0);

/// Hook of the ProfileSelect row-populate template `FUN_140876c80(rowModel, rowProxy, ...)`, run
/// once per visible row with a per-slot row model. Our pushes happen before the original: it
/// destroys the row proxy's embedded `CSScaleformValue` at its end, so a post-call resolve would
/// operate on a released value.
pub(crate) unsafe extern "system" fn profile_row_populate_hook(
    row_model: usize,
    row_proxy: usize,
    arg3: usize,
    arg4: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = PROFILE_ROW_POPULATE_ORIG.load(Ordering::SeqCst);
    if orig == null || orig == HOOK_ORIGINAL_UNSET {
        // Can't call through; mirror the native return (the row model pointer) rather than crash.
        return row_model;
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    // Staged row-model strings and the pointers they displaced: each buffer outlives the native
    // call that reads it, and each field is restored afterwards. Browse timestamps go into Location,
    // not PlayTime, so filename and timestamp share one line.
    let mut staged_player_name: Option<(usize, Vec<u16>)> = None;
    let mut staged_location: Option<(usize, Vec<u16>)> = None;
    let mut drive_strip_focus: Option<er_save_picker_core::DriveStripFocus> = None;
    if row_model != 0
        && row_model != null
        && row_proxy != 0
        && row_proxy != null
        && PROFILE_STATS_PUSH_IN_PROGRESS.swap(1, Ordering::SeqCst) == 0
    {
        let base = game_module_base().unwrap_or(null);
        // This template populates every character-summary surface in the game; rows that are not
        // our edited ProfileSelect rows reach the original untouched.
        if base != null && unsafe { row_is_stats_panel_template(base, row_proxy) } {
            let slot = unsafe { safe_read_i32(row_model + PROFILE_ROW_MODEL_SLOT_08_OFFSET) }
                .unwrap_or(-1);
            // Save slot 0's row and the transient current-player row share slot index 0.
            let current_player_row = building_current_player_row();
            let picker_row = (0..crate::save_picker::PICKER_ROW_COUNT as i32)
                .contains(&slot)
                .then_some(slot as usize);
            // `Some` when the picker owns the row. A browse row (file or navigation entry) has a
            // staged record of zeros, so Level and PlayTime are hidden and Location shows the file's
            // last-write time, or is hidden when there is none. `None` means exactly what the game
            // drew; the visibility re-assert runs only once some row was hidden.
            let slot_info = picker_row.and_then(save_picker_row_slot_info);
            drive_strip_focus = slot_info.as_ref().and_then(|info| info.drive_strip_focus);
            // Merged row header: name, `RL <level>` and `WL <max weapon level>` as one `PlayerName`
            // string. Composed before the visibility decision, which keeps the separate `Level`
            // caption and value on any row without a header. Character rows only, gated on
            // `slot_info` (picker ownership), not `picker_row` (true of every slot 0..10).
            let merged_header = if slot_info.is_none() && stats_panel_enabled() {
                unsafe { ensure_profile_slot_stats_cached(base) };
                let name = if current_player_row {
                    build_loaded_char_name().or_else(|| profile_slot_name(slot))
                } else {
                    profile_slot_name(slot)
                };
                name.map(|name| {
                    let mut values = ProfileRowHeaderValues::from_name(name);
                    // `rowModel + 0x88` is the level the native `Level` field formats, from the
                    // slot's ProfileSummary record, which may describe another character (observed
                    // 2026-08-07 on `100-Lilbro`: slot 1 showed RL 7 for an RL 90 body). A save
                    // slot uses the body decode and falls back to the record; the current-player
                    // row's word is the live level.
                    let row_level =
                        unsafe { safe_read_i32(row_model + PROFILE_ROW_MODEL_LEVEL_88_OFFSET) };
                    let level = if current_player_row {
                        row_level
                    } else {
                        profile_slot_level(slot).or(row_level)
                    };
                    if let Some(level) = level {
                        values = values.with_rune_level(level);
                    }
                    // WL has no native field; same source as the level.
                    let weapon_level = if current_player_row {
                        build_loaded_char_weapon_level()
                    } else {
                        profile_slot_weapon_level(slot)
                    };
                    if let Some(wl) = weapon_level {
                        values = values.with_weapon_level(i32::from(wl));
                    }
                    er_loading_portrait_core::profile_row_label::row_header_label(&values)
                })
            } else {
                None
            };
            // `Location` is formatted from the slot's ProfileSummary record. When that record is
            // another character's, the row-model build hook lends it the place id this save
            // evidences for the body's map; the field is hidden only when there is none. The
            // current-player row is exempt: its location comes from the live player.
            let record_is_this_characters = current_player_row
                || slot_info.is_some()
                || unsafe { profile_slot_location_is_this_characters(slot) };
            let repair_place_name = if record_is_this_characters {
                None
            } else {
                profile_slot_place_name_id(slot)
            };
            let location_available = record_is_this_characters || repair_place_name.is_some();
            let (want_visibility, last_saved) = match slot_info {
                Some(info) => (
                    RowSlotFieldVisibility::browse_row(
                        info.location.is_some(),
                        info.er_stats,
                        info.drive_cell_count,
                    ),
                    info.location,
                ),
                None if merged_header.is_some() => (
                    RowSlotFieldVisibility::native_merged(location_available),
                    None,
                ),
                None => (RowSlotFieldVisibility::NATIVE, None),
            };
            if !location_available && merged_header.is_some() {
                let rows = PROFILE_ROW_FOREIGN_LOCATION_ROWS.fetch_add(1, Ordering::SeqCst) + 1;
                if rows <= 10 || rows.is_power_of_two() {
                    append_autoload_debug(format_args!(
                        "stats-text: slot {slot} Location WITHHELD -- its record is another character's (body map 0x{:08x}); neither a consistent record in this save nor the game's own WORLD_MAP_PLACE_NAME_PARAM_ST / BONFIRE_WARP_PARAM_ST names that map, so there is no place name to show (rows={rows})",
                        profile_slot_saved_map(slot).unwrap_or(0)
                    ));
                }
            }
            if want_visibility != RowSlotFieldVisibility::NATIVE
                || PROFILE_ROW_SLOT_INFO_HIDDEN_ROWS.load(Ordering::SeqCst) != 0
            {
                let (hidden, shown) =
                    unsafe { apply_row_slot_info_visibility(base, row_proxy, want_visibility) };
                if merged_header.is_some() {
                    let rows = PROFILE_ROW_MERGED_HEADER_ROWS.fetch_add(1, Ordering::SeqCst) + 1;
                    if rows <= 4 || rows.is_power_of_two() {
                        append_autoload_debug(format_args!(
                            "stats-text: per-row merged header slot={slot} hidden={hidden} shown={shown} on row=0x{row_proxy:x} (rows={rows})"
                        ));
                    }
                }
            }
            if let Some(text) = last_saved {
                let utf16: Vec<u16> = text.encode_utf16().chain(core::iter::once(0)).collect();
                match unsafe { stage_row_model_location(row_model, utf16.as_ptr()) } {
                    Some(displaced) => {
                        let rows = PROFILE_ROW_LAST_SAVED_ROWS.fetch_add(1, Ordering::SeqCst) + 1;
                        if rows <= 4 || rows.is_power_of_two() {
                            append_autoload_debug(format_args!(
                                "save-picker: row slot={slot} shows last-saved '{text}' in top-right Location (rows={rows})"
                            ));
                        }
                        staged_location = Some((displaced, utf16));
                    }
                    None => {
                        let fails = PROFILE_ROW_LAST_SAVED_STAGE_FAILURES
                            .fetch_add(1, Ordering::SeqCst)
                            + 1;
                        if fails <= 4 {
                            append_autoload_debug(format_args!(
                                "save-picker: last-saved '{text}' NOT staged on slot={slot} -- row model 0x{row_model:x} location field unreadable (fails={fails})"
                            ));
                        }
                    }
                }
            }
            // Picker rows: `PlayerName` is the filename or title, `ErStats` the details, `Location`
            // the timestamp, and only the drive row fills its `DriveCell_*` children. Every picker
            // row rewrites those children so a recycled drive strip cannot leak into file rows.
            if let Some(row) = picker_row {
                let blank = [0u16];
                let _ = unsafe { push_stats_text_on_row(base, row_proxy, "ErCharStats\0", &blank) };
                for (cell, field) in er_gfx::title_05_010::DRIVE_CELL_FIELD_NAMES
                    .iter()
                    .enumerate()
                {
                    let text = save_picker_drive_cell_text(row, cell).unwrap_or_else(|| vec![0]);
                    let mut field_name = String::with_capacity(field.len() + 1);
                    field_name.push_str(field);
                    field_name.push('\0');
                    let pushed =
                        unsafe { push_stats_text_on_row(base, row_proxy, &field_name, &text) };
                    if !pushed && row == 0 && cell == 0 {
                        let fails = PROFILE_STATS_PUSH_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
                        if fails <= 4 {
                            append_autoload_debug(format_args!(
                                "save-picker: DriveCell_* push REJECTED on row=0x{row_proxy:x} (05_010 GFX edit not live?) (fails={fails})"
                            ));
                        }
                    }
                }
                let path = save_picker_current_path_text(row).unwrap_or_else(|| vec![0]);
                let _ = unsafe {
                    push_stats_text_on_row(
                        base,
                        row_proxy,
                        PROFILE_ROW_CURRENT_PATH_FIELD_NAME,
                        &path,
                    )
                };
            }
            let browse_lines = picker_row.and_then(save_picker_browse_stats_lines);
            if let Some((top, bottom)) = browse_lines {
                let seen = PROFILE_STATS_ROW_POPULATES.fetch_add(1, Ordering::SeqCst) + 1;
                let merged = merge_scaleform_html_utf16_lines(&top, &bottom);
                let pushed =
                    unsafe { push_stats_text_on_row(base, row_proxy, "ErStats\0", &merged) };
                if pushed {
                    let subs = PROFILE_STATS_SETTEXT_SUBS.fetch_add(1, Ordering::SeqCst) + 1;
                    if subs <= 4 {
                        append_autoload_debug(format_args!(
                            "save-picker: pushed inline browse-row info slot={slot} on row=0x{row_proxy:x} (row_triggers={seen} subs={subs})"
                        ));
                    }
                } else {
                    let fails = PROFILE_STATS_PUSH_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
                    if fails <= 4 {
                        append_autoload_debug(format_args!(
                            "save-picker: inline browse-row info push REJECTED slot={slot} on row=0x{row_proxy:x} pushed={pushed} (05_010 GFX edit not live?) (fails={fails})"
                        ));
                    }
                }
            } else if stats_panel_enabled() {
                let cache_loaded = unsafe { ensure_profile_slot_stats_cached(base) };
                // Falls back to the loaded character only when the whole cache failed to load.
                let attrs = profile_slot_attributes(slot).or_else(|| {
                    if cache_loaded {
                        None
                    } else {
                        build_loaded_char_attributes()
                    }
                });
                // Staged whether or not the attributes decoded: `NATIVE_MERGED` already hid the
                // `Level` caption this header replaces.
                if let Some(header) = merged_header.as_deref() {
                    let header_utf16 = nul_terminated_utf16(header);
                    PROFILE_PLAYER_NAME_PUSH_ATTEMPTS.fetch_add(1, Ordering::SeqCst);
                    match unsafe { stage_row_model_player_name(row_model, header_utf16.as_ptr()) } {
                        Some(displaced) => {
                            let subs =
                                PROFILE_PLAYER_NAME_SETTEXT_SUBS.fetch_add(1, Ordering::SeqCst) + 1;
                            if subs <= 4 {
                                append_autoload_debug(format_args!(
                                    "stats-text: staged merged PlayerName slot={slot} header='{header}' on row_model=0x{row_model:x} row=0x{row_proxy:x}"
                                ));
                            }
                            staged_player_name = Some((displaced, header_utf16));
                        }
                        None => {
                            PROFILE_PLAYER_NAME_PUSH_FAILURES.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
                if let Some(attrs) = attrs {
                    let seen = PROFILE_STATS_ROW_POPULATES.fetch_add(1, Ordering::SeqCst) + 1;
                    let stats = build_stats_compact_html_utf16(&attrs);
                    let blank = [0u16];
                    let _ = unsafe { push_stats_text_on_row(base, row_proxy, "ErStats\0", &blank) };
                    let pushed =
                        unsafe { push_stats_text_on_row(base, row_proxy, "ErCharStats\0", &stats) };
                    debug_assert_eq!("ErStats", er_gfx::title_05_010::STATS_FIELD_NAME);
                    debug_assert_eq!("ErCharStats", er_gfx::title_05_010::CHAR_STATS_FIELD_NAME);
                    if pushed {
                        let subs = PROFILE_STATS_SETTEXT_SUBS.fetch_add(1, Ordering::SeqCst) + 1;
                        if subs <= 4 {
                            append_autoload_debug(format_args!(
                                "stats-text: pushed merged ErStats slot={slot} on row=0x{row_proxy:x} (row_triggers={seen} subs={subs})"
                            ));
                        }
                    } else {
                        let fails = PROFILE_STATS_PUSH_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
                        if fails <= 4 {
                            append_autoload_debug(format_args!(
                                "stats-text: merged ErStats push REJECTED slot={slot} on row=0x{row_proxy:x} pushed={pushed} (05_010 GFX edit not live?) (fails={fails})"
                            ));
                        }
                    }
                }
            }
            unsafe {
                crate::startup_hooks::profile_editor_runtime_tick(
                    base,
                    row_proxy,
                    row_model,
                    slot,
                    "profile-row-populate",
                )
            };
        }
        PROFILE_STATS_PUSH_IN_PROGRESS.store(0, Ordering::SeqCst);
    }
    // The row proxy is setter-valid only before the original runs (its teardown invalidates the
    // setter path). Native hover later changes only the Cursor's visibility, keeping this geometry.
    if let Some(focus) = drive_strip_focus
        && let Ok(base) = game_module_base()
    {
        if unsafe { crate::startup_hooks::apply_drive_row_native_cursor(base, row_proxy, focus) } {
            let applies = PROFILE_DRIVE_NATIVE_CURSOR_APPLIES.fetch_add(1, Ordering::SeqCst) + 1;
            if applies <= 4 || applies.is_power_of_two() {
                append_autoload_debug(format_args!(
                    "save-picker: native drive-row Cursor constrained to focus={focus:?} inside populate ownership (applies={applies})"
                ));
            }
        } else {
            let failures = PROFILE_DRIVE_NATIVE_CURSOR_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
            if failures <= 4 || failures.is_power_of_two() {
                append_autoload_debug(format_args!(
                    "save-picker: native drive-row Cursor transform FAILED inside populate ownership focus={focus:?} row=0x{row_proxy:x} (failures={failures})"
                ));
            }
        }
    }
    let ret = unsafe { f(row_model, row_proxy, arg3, arg4) };
    // Restore the row model's own pointers; the UTF-16 buffers drop here, after the read.
    if let Some((displaced, _utf16)) = staged_player_name {
        unsafe { restore_row_model_player_name(row_model, displaced) };
    }
    if let Some((displaced, _utf16)) = staged_location {
        unsafe { restore_row_model_location(row_model, displaced) };
    }
    ret
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_font_size_injects_into_existing_colored_stats_fonts_without_outer_font_wrap() {
        let body = "<font color=\"#8f887a\">VIG</font><font color=\"#e0736b\"><b>50</b></font>";
        let sized = scaleform_html_size_existing_font_tags(body, 20);
        assert_eq!(
            sized,
            "<font size=\"20\" color=\"#8f887a\">VIG</font><font size=\"20\" color=\"#e0736b\"><b>50</b></font>"
        );
        assert!(
            !sized.contains("<font size=\"20\"><font"),
            "nested outer font tags made Scaleform render the stats line blank"
        );
    }

    #[test]
    fn live_font_size_keeps_existing_font_size_attributes() {
        let body = "<font size=\"19\" color=\"#8f887a\">VIG</font>";
        let sized = scaleform_html_size_existing_font_tags(body, 20);
        assert_eq!(sized, body);
    }
}
