use super::*;

static PROFILE_05_010_EDITOR_GFX_CACHE: OnceLock<Mutex<Vec<Vec<u8>>>> = OnceLock::new();
static TEXT_INPUT_02_990_RUNTIME_EDITED: OnceLock<Vec<u8>> = OnceLock::new();
static TEXT_INPUT_02_990_RUNTIME_SERVES: AtomicUsize = AtomicUsize::new(0);
static TEXT_INPUT_02_990_RUNTIME_FAILURES: AtomicUsize = AtomicUsize::new(0);
static TEXT_INPUT_02_990_CANONICAL_URL: &[u8] = b"data0:/menu/win/02_990_textinput.gfx\0";
// The System>Quit link field's derivation of the same payload: it keeps and widens the movie's
// chrome, which the picker's hides.
#[cfg(feature = "quit-rows")]
static BUILD_URL_02_990_RUNTIME_EDITED: OnceLock<Vec<u8>> = OnceLock::new();
#[cfg(feature = "quit-rows")]
static BUILD_URL_02_990_RUNTIME_SERVES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "quit-rows")]
static BUILD_URL_02_990_RUNTIME_FAILURES: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn install_profile_select_table_diag_hook() {
    if PROFILE_SELECT_TABLE_DIAG_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "profileselect-table-diag: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(target) = game_rva_for_hook(PROFILE_RENDERER_REFRESH_RVA as u32) else {
        return;
    };
    match unsafe {
        MhHook::new(
            target as *mut c_void,
            profile_select_table_diag_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            PROFILE_SELECT_TABLE_DIAG_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if unsafe { hook.queue_enable() }.is_err() {
                append_autoload_debug(format_args!(
                    "profileselect-table-diag: queue_enable failed for 0x{target:x}"
                ));
                return;
            }
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "profileselect-table-diag: MhHook::new failed: {status:?}"
            ));
            return;
        }
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            PROFILE_SELECT_TABLE_DIAG_INSTALLED.store(1, Ordering::SeqCst);
            // The same once-per-process mid hook er-quit-menu-core's installer arms; it writes
            // `+0x54`, past the bytes this entry detour covers.
            let mid_hook = unsafe {
                er_quit_menu_core::profile_table_mid_hook::install_profile_table_mid_hook()
            };
            append_autoload_debug(format_args!(
                "profileselect-table-diag: hooked native profile builder 0x{target:x} (read-only table-state trace); mid_hook_armed={mid_hook}"
            ));
        }
        status => append_autoload_debug(format_args!(
            "profileselect-table-diag: MH_ApplyQueued failed: {status:?}"
        )),
    }
}

pub(crate) fn install_profile_renderer_teardown_spare_hook() {
    if PROFILE_RENDERER_TEARDOWN_HOOK_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "loading-portrait: teardown-spare MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(target) = game_rva_for_hook(PROFILE_RENDERER_TEARDOWN_RVA as u32) else {
        return;
    };
    match unsafe {
        MhHook::new(
            target as *mut c_void,
            profile_renderer_teardown_spare_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            PROFILE_RENDERER_TEARDOWN_HOOK_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if unsafe { hook.queue_enable() }.is_err() {
                append_autoload_debug(format_args!(
                    "loading-portrait: teardown-spare queue_enable failed for 0x{target:x}"
                ));
                return;
            }
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "loading-portrait: teardown-spare MhHook::new failed: {status:?}"
            ));
            return;
        }
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            PROFILE_RENDERER_TEARDOWN_HOOK_INSTALLED.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "loading-portrait: hooked profile-renderer teardown 0x{target:x} to spare slot0 for the now-loading portrait"
            ));
        }
        status => append_autoload_debug(format_args!(
            "loading-portrait: teardown-spare MH_ApplyQueued failed: {status:?}"
        )),
    }
}

/// Build (once, cached for the process lifetime) the neutral-background TPF003 blob for a stats-panel
/// slot: a solid `STATS_PANEL_BG_RGBA` `STATS_PANEL_TEX_DIM` square, uncompressed legacy-RGBA8 DDS,
/// wrapped in a one-entry TPF whose entry name == the slot's `STATS_PANEL_SYSTEX_KEYS` (which becomes
/// the GLOBAL_TexRepository GPU key). Held alive forever so the engine's deferred GPU upload never
/// reads freed bytes. Pure CPU; no native call, no disk.
pub(crate) fn stats_panel_tpf_blob(slot: usize) -> Option<&'static [u8]> {
    static BLOBS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    let blobs = BLOBS.get_or_init(|| {
        (0..STATS_PANEL_SLOT_COUNT)
            .map(|s| {
                let img = er_tpf::DdsImage::solid(
                    STATS_PANEL_TEX_DIM,
                    STATS_PANEL_TEX_DIM,
                    STATS_PANEL_BG_RGBA,
                );
                let dds = img.to_dds_bytes_with(er_tpf::DdsHeaderMode::LegacyRgba8);
                er_tpf::Tpf::single_pc(STATS_PANEL_SYSTEX_KEYS[s], dds, 1)
                    .build()
                    .unwrap_or_default()
            })
            .collect()
    });
    match blobs.get(slot) {
        Some(b) if !b.is_empty() => Some(b.as_slice()),
        _ => None,
    }
}

/// Stats-panel product mode: register the neutral-background texture for each ProfileSelect save slot
/// under its unique `STATS_PANEL_SYSTEX_KEYS` via the engine's in-memory `CS::CreateTpfResCap`
/// factory (the raw-(ptr,len) TPF->GPU path the now-loading forge uses). Runs on the CSTaskImp game
/// task, validates every precondition before the first native call, wraps each call in
/// `catch_unwind`, and latches a slot's bit in `STATS_PANEL_TEX_REGISTERED_MASK` only on a non-null
/// TpfResCap, so a null repo during boot retries next tick. The visible-surface redirect is in the
/// Scaleform bind observer. Uploads cost no per-frame GX work, unlike 10 concurrent
/// CSMenuProfModelRend renderers (the 0x1aee465 crash).
pub(crate) unsafe fn maybe_register_stats_panel_textures(base: usize) {
    if !stats_panel_enabled() {
        return;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if base == 0 || base == null {
        STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_BASE_UNRESOLVED, Ordering::SeqCst);
        return;
    }
    let all: usize = (1 << STATS_PANEL_SLOT_COUNT) - 1;
    if STATS_PANEL_TEX_REGISTERED_MASK.load(Ordering::SeqCst) & all == all {
        return; // every slot already registered
    }
    // Both repos non-null means graphics are initialized; until then retry next tick without using
    // up a register attempt. Resolved, not added: these 2.7.2.0 `.data` globals move between builds,
    // and a raw read succeeds with the wrong pointer (on 1.17 it reached `CreateTpfResCap` and
    // divided by zero).
    let Some(tpf_repo_slot) = er_game_base::game_build::resolve_game_address(
        base + GLOBAL_TPF_REPOSITORY_RVA,
        "GLOBAL_TPF_REPOSITORY_RVA",
    ) else {
        STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_TPF_REPO_NULL, Ordering::SeqCst);
        return;
    };
    let tpf_repo = unsafe { safe_read_usize(tpf_repo_slot) }.unwrap_or(0);
    if tpf_repo == 0 || tpf_repo == null {
        STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_TPF_REPO_NULL, Ordering::SeqCst);
        return;
    }
    let Some(tex_repo_slot) = er_game_base::game_build::resolve_game_address(
        base + GLOBAL_TEX_REPOSITORY_RVA,
        "GLOBAL_TEX_REPOSITORY_RVA",
    ) else {
        STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_TEX_REPO_NULL, Ordering::SeqCst);
        return;
    };
    let tex_repo = unsafe { safe_read_usize(tex_repo_slot) }.unwrap_or(0);
    if tex_repo == 0 || tex_repo == null {
        STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_TEX_REPO_NULL, Ordering::SeqCst);
        return;
    }
    // `CREATE_TPF_RESCAP_RVA` is the 2.7.2.0 `CreateTpfResCap` (0xb85260); resolving refuses it on
    // any other build (called raw on 1.17 it faulted reading [null+0x25], 2026-08-29).
    let Some(create_rescap_address) = er_game_base::game_build::resolve_game_address(
        base + CREATE_TPF_RESCAP_RVA,
        "CREATE_TPF_RESCAP_RVA",
    ) else {
        STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_BASE_UNRESOLVED, Ordering::SeqCst);
        return;
    };
    let create_rescap: unsafe extern "system" fn(
        usize,
        *const u16,
        *const u8,
        u64,
        u8,
        u32,
    ) -> usize = unsafe { std::mem::transmute(create_rescap_address) };
    for (slot, systex_key) in STATS_PANEL_SYSTEX_KEYS
        .iter()
        .enumerate()
        .take(STATS_PANEL_SLOT_COUNT)
    {
        if STATS_PANEL_TEX_REGISTERED_MASK.load(Ordering::SeqCst) & (1 << slot) != 0 {
            continue;
        }
        let Some(tpf_bytes) = stats_panel_tpf_blob(slot) else {
            STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_BLOB_EMPTY, Ordering::SeqCst);
            continue;
        };
        let name_z: Vec<u16> = systex_key
            .encode_utf16()
            .chain(core::iter::once(0))
            .collect();
        STATS_PANEL_TEX_REGISTER_ATTEMPTS.fetch_add(1, Ordering::SeqCst);
        let ptr = tpf_bytes.as_ptr();
        let len = tpf_bytes.len() as u64;
        let container = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            create_rescap(tpf_repo, name_z.as_ptr(), ptr, len, 0, 0)
        }));
        match container {
            Ok(c) if c != 0 && c != null => {
                STATS_PANEL_TEX_REGISTERED_MASK.fetch_or(1 << slot, Ordering::SeqCst);
                // Clears the boot-time TPF_REPO_NULL retry marker.
                STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_NONE, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "stats-panel: registered neutral bg for slot {slot} key='{}' rescap=0x{c:x} (mask=0x{:x})",
                    STATS_PANEL_SYSTEX_KEYS[slot],
                    STATS_PANEL_TEX_REGISTERED_MASK.load(Ordering::SeqCst)
                ));
            }
            Ok(_) => {
                STATS_PANEL_TEX_REGISTER_FAILURES.fetch_add(1, Ordering::SeqCst);
                STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_RESCAP_NULL, Ordering::SeqCst);
            }
            Err(_) => {
                STATS_PANEL_TEX_REGISTER_FAILURES.fetch_add(1, Ordering::SeqCst);
                STATS_PANEL_LAST_ERROR.store(STATS_PANEL_ERR_PANIC, Ordering::SeqCst);
            }
        }
    }
}

/// Parse the trailing 2-digit slot index (`00`..`09`) from a `systex_menu_profileNN` target DLString.
/// Returns `Some(0..=9)` only for a target that actually looks like the profile SYSTEX key, else `None`
/// (so we never redirect the status-face / kick-face / decorative binds).
pub(crate) unsafe fn systex_profile_target_slot(target_ptr: usize) -> Option<usize> {
    let mut buf = [0u8; 96];
    let n = unsafe { copy_ascii_preview(target_ptr, &mut buf) };
    if n < 2 {
        return None;
    }
    let s = &buf[..n];
    let mut lower = [0u8; 96];
    for (i, b) in s.iter().enumerate() {
        lower[i] = b.to_ascii_lowercase();
    }
    let lower = &lower[..n];
    if !lower
        .windows(b"systex_menu_profile".len())
        .any(|w| w == b"systex_menu_profile")
    {
        return None;
    }
    let d1 = s[n - 2];
    let d0 = s[n - 1];
    if !d1.is_ascii_digit() || !d0.is_ascii_digit() {
        return None;
    }
    let slot = ((d1 - b'0') as usize) * 10 + (d0 - b'0') as usize;
    if slot < STATS_PANEL_SLOT_COUNT {
        Some(slot)
    } else {
        None
    }
}

pub(crate) unsafe extern "system" fn title_menu_resource_acquire_observer_hook(
    this: usize,
    load_params: usize,
    param3: u8,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let filename_ptr = if load_params != 0 && load_params != null {
        unsafe { safe_read_usize(load_params + 0x8) }.unwrap_or(null)
    } else {
        null
    };
    let hit = TITLE_MENU_RESOURCE_ACQUIRE_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    let caller_rva = trace_first_game_caller_rva();
    TITLE_MENU_RESOURCE_ACQUIRE_LAST_THIS.store(this, Ordering::SeqCst);
    TITLE_MENU_RESOURCE_ACQUIRE_LAST_LOAD_PARAMS.store(load_params, Ordering::SeqCst);
    TITLE_MENU_RESOURCE_ACQUIRE_LAST_FILENAME_PTR.store(filename_ptr, Ordering::SeqCst);
    TITLE_MENU_RESOURCE_ACQUIRE_LAST_PARAM3.store(param3 as usize, Ordering::SeqCst);
    TITLE_MENU_RESOURCE_ACQUIRE_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    let is_title_logo = unsafe { wide_ascii_contains_ci(filename_ptr, b"05_001_title_logo") }
        || unsafe { wide_ascii_contains_ci(filename_ptr, b"05_001_title") };

    let orig = TITLE_MENU_RESOURCE_ACQUIRE_ORIG.load(Ordering::SeqCst);
    let ret = if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize, usize, u8) -> usize =
            unsafe { std::mem::transmute(orig) };
        unsafe { f(this, load_params, param3) }
    } else {
        null
    };
    TITLE_MENU_RESOURCE_ACQUIRE_LAST_RET.store(ret, Ordering::SeqCst);

    if is_title_logo {
        let logo_hit = TITLE_MENU_RESOURCE_ACQUIRE_LOGO_HITS.fetch_add(1, Ordering::SeqCst) + 1;
        let mut name = [0u8; 128];
        let name_len = unsafe { copy_wide_ascii_preview(filename_ptr, &mut name) };
        let name = core::str::from_utf8(&name[..name_len]).unwrap_or("?");
        append_autoload_debug(format_args!(
            "title-resource-observer: AcquireMenuResource title-logo hit={logo_hit} total={hit} this=0x{this:x} load_params=0x{load_params:x} filename_ptr=0x{filename_ptr:x} filename='{name}' param3={param3} ret=0x{ret:x} caller_rva=0x{caller_rva:x}; observe-only"
        ));
    } else if hit <= 24 {
        let mut name = [0u8; 96];
        let name_len = unsafe { copy_wide_ascii_preview(filename_ptr, &mut name) };
        let name = core::str::from_utf8(&name[..name_len]).unwrap_or("?");
        append_autoload_debug(format_args!(
            "title-resource-observer: AcquireMenuResource sample total={hit} filename='{name}' ret=0x{ret:x} caller_rva=0x{caller_rva:x}"
        ));
    }
    ret
}

fn profile_05_010_editor_hot_gfx() -> Result<Option<(usize, usize, u64)>, String> {
    let Some(editor_dir) = std::env::var_os("ER_PROFILE_05_010_EDITOR_DIR") else {
        return Ok(None);
    };
    let editor_dir = std::path::PathBuf::from(editor_dir);
    let Some(pi_local_dir) = editor_dir.parent() else {
        return Ok(None);
    };
    let path = pi_local_dir.join("profile-05-010-manual-layout.gfx");
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if !(64..=0x0100_0000).contains(&bytes.len())
        || bytes.first() != Some(&b'G')
        || bytes.get(1) != Some(&b'F')
        || bytes.get(2) != Some(&b'X')
    {
        return Err(format!(
            "{} is not a plausible GFX payload (len={})",
            path.display(),
            bytes.len()
        ));
    }
    let fnv = er_gfx::fnv1a64(&bytes);
    let cache = PROFILE_05_010_EDITOR_GFX_CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let mut cache = cache
        .lock()
        .map_err(|_| "profile editor hot GFX cache poisoned".to_owned())?;
    if let Some(existing) = cache
        .iter()
        .find(|existing| existing.len() == bytes.len() && er_gfx::fnv1a64(existing) == fnv)
    {
        return Ok(Some((existing.as_ptr() as usize, existing.len(), fnv)));
    }
    append_autoload_debug(format_args!(
        "stats-panel: 05_010 editor hot GFX cached {} len={} fnv=0x{fnv:016x}",
        path.display(),
        bytes.len()
    ));
    cache.push(bytes);
    let cached = cache
        .last()
        .expect("just-pushed 05_010 editor hot GFX cache entry");
    Ok(Some((cached.as_ptr() as usize, cached.len(), fnv)))
}

/// Stats-panel 05_010_ProfileSelect runtime edit: derive
/// the stats-panel movie (face box removed, `ErStats` field added, left column reflowed -- see
/// `er_gfx::title_05_010`) from the native MemoryFile's own vanilla payload, cache it for the
/// process lifetime, and swap the native file's data/len/cursor onto the cached buffer. In editor
/// mode (`ER_PROFILE_05_010_EDITOR_DIR`), prefer the rebuilt `target/pi-local/profile-05-010-manual-layout.gfx`
/// and cache each version, so rebuild-only controls hot-reload on the next ProfileSelect movie open.
/// Any failure leaves the native file untouched.
pub(crate) unsafe fn profile_05_010_swap_to_edited(base: usize, file: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if file == 0 || file == null || file == HOOK_ORIGINAL_UNSET {
        return false;
    }
    let fail = |reason: core::fmt::Arguments<'_>| {
        PROFILE_05_010_RUNTIME_EDIT_FAILURES.fetch_add(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "stats-panel: 05_010 runtime edit FAIL-CLOSED (serving native vanilla): {reason}"
        ));
        false
    };
    let vtable = unsafe { safe_read_usize(file) }.unwrap_or(0);
    if vtable
        != er_game_base::mem::game_data_addr(
            base,
            SCALEFORM_MEMORY_FILE_VTABLE_RVA,
            "SCALEFORM_MEMORY_FILE_VTABLE_RVA",
        )
    {
        return fail(format_args!(
            "unexpected file vtable 0x{vtable:x} (want MemoryFile 0x{:x})",
            er_game_base::mem::game_data_addr(
                base,
                SCALEFORM_MEMORY_FILE_VTABLE_RVA,
                "SCALEFORM_MEMORY_FILE_VTABLE_RVA"
            )
        ));
    }
    match profile_05_010_editor_hot_gfx() {
        Ok(Some((ptr, len, fnv))) => {
            unsafe {
                core::ptr::write(
                    (file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) as *mut usize,
                    ptr,
                );
                core::ptr::write(
                    (file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) as *mut u32,
                    len as u32,
                );
                core::ptr::write((file + SCALEFORM_MEMORY_FILE_CURSOR_OFFSET) as *mut u32, 0);
            }
            PROFILE_05_010_RUNTIME_EDIT_OUTPUT_LEN.store(len, Ordering::SeqCst);
            PROFILE_05_010_RUNTIME_EDIT_OUTPUT_VALIDATED.store(3, Ordering::SeqCst);
            PROFILE_05_010_RUNTIME_EDIT_SERVES.fetch_add(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "stats-panel: 05_010 editor hot GFX served len={len} fnv=0x{fnv:016x}"
            ));
            return true;
        }
        Ok(None) => {}
        Err(err) => {
            return fail(format_args!("editor hot GFX unavailable: {err}"));
        }
    }
    let edited = match PROFILE_05_010_RUNTIME_EDITED.get() {
        Some(cached) => cached,
        None => {
            let data =
                unsafe { safe_read_usize(file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) }.unwrap_or(0);
            let len =
                unsafe { safe_read_i32(file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) }.unwrap_or(0);
            if data == 0 || data == null || !(64..=0x0100_0000).contains(&len) {
                return fail(format_args!(
                    "implausible payload data=0x{data:x} len={len}"
                ));
            }
            let len = len as usize;
            let magic_ok = unsafe { safe_read_u8(data) } == Some(b'G')
                && unsafe { safe_read_u8(data + 1) } == Some(b'F')
                && unsafe { safe_read_u8(data + 2) } == Some(b'X')
                && unsafe { safe_read_u8(data + len - 1) }.is_some();
            if !magic_ok {
                return fail(format_args!(
                    "payload at 0x{data:x} len={len} is unreadable or not GFX-magic"
                ));
            }
            let vanilla = unsafe { core::slice::from_raw_parts(data as *const u8, len) };
            PROFILE_05_010_RUNTIME_EDIT_INPUT_LEN.store(len, Ordering::SeqCst);
            let known = er_gfx::title_05_010::is_known_vanilla(vanilla);
            PROFILE_05_010_RUNTIME_EDIT_INPUT_CLASS
                .store(if known { 1 } else { 2 }, Ordering::SeqCst);
            match er_gfx::title_05_010::stats_panel(vanilla) {
                Ok(out) => {
                    PROFILE_05_010_RUNTIME_EDIT_OUTPUT_LEN.store(out.len(), Ordering::SeqCst);
                    let validated = out.len() == er_gfx::title_05_010::EDITED_LEN
                        && er_gfx::fnv1a64(&out) == er_gfx::title_05_010::EDITED_FNV1A64;
                    PROFILE_05_010_RUNTIME_EDIT_OUTPUT_VALIDATED
                        .store(if validated { 1 } else { 2 }, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "stats-panel: 05_010 runtime edit derived in={len} out={} known_vanilla={known} out_fnv=0x{:016x}",
                        out.len(),
                        er_gfx::fnv1a64(&out)
                    ));
                    PROFILE_05_010_RUNTIME_EDITED.get_or_init(|| out)
                }
                Err(err) => {
                    return fail(format_args!("in={len} known_vanilla={known}: {err}"));
                }
            }
        }
    };
    unsafe {
        core::ptr::write(
            (file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) as *mut usize,
            edited.as_ptr() as usize,
        );
        core::ptr::write(
            (file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) as *mut u32,
            edited.len() as u32,
        );
        core::ptr::write((file + SCALEFORM_MEMORY_FILE_CURSOR_OFFSET) as *mut u32, 0);
    }
    PROFILE_05_010_RUNTIME_EDIT_SERVES.fetch_add(1, Ordering::SeqCst);
    true
}

/// Where one 02_990 derivation's cache, counters, log tag and transform live together.
///
/// Two cache keys (`02_990_TextInput_PathEditor` and `02_990_TextInput_BuildUrl`) redirect to the
/// same canonical vanilla payload and derive different movies from it, so each has its own.
struct TextInput02990Derivation {
    cache: &'static OnceLock<Vec<u8>>,
    serves: &'static AtomicUsize,
    failures: &'static AtomicUsize,
    tag: &'static str,
    derive: fn(&[u8]) -> Result<Vec<u8>, String>,
}

/// Derive-and-swap one 02_990 MemoryFile in place, fail-closed onto the untouched native payload.
unsafe fn text_input_02_990_swap(
    base: usize,
    file: usize,
    derivation: &TextInput02990Derivation,
) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let tag = derivation.tag;
    let fail = |reason: core::fmt::Arguments<'_>| {
        derivation.failures.fetch_add(1, Ordering::SeqCst);
        append_autoload_debug(format_args!("{tag}: 02_990 GFX edit FAIL-CLOSED: {reason}"));
        false
    };
    if file == 0 || file == null || file == HOOK_ORIGINAL_UNSET {
        return fail(format_args!("invalid MemoryFile 0x{file:x}"));
    }
    let vtable = unsafe { safe_read_usize(file) }.unwrap_or(0);
    if vtable
        != er_game_base::mem::game_data_addr(
            base,
            SCALEFORM_MEMORY_FILE_VTABLE_RVA,
            "SCALEFORM_MEMORY_FILE_VTABLE_RVA",
        )
    {
        return fail(format_args!("unexpected MemoryFile vtable 0x{vtable:x}"));
    }
    let edited = match derivation.cache.get() {
        Some(edited) => edited,
        None => {
            let data =
                unsafe { safe_read_usize(file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) }.unwrap_or(0);
            let len =
                unsafe { safe_read_i32(file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) }.unwrap_or(0);
            if data == 0 || data == null || !(64..=0x0010_0000).contains(&len) {
                return fail(format_args!(
                    "implausible payload data=0x{data:x} len={len}"
                ));
            }
            let vanilla = unsafe { core::slice::from_raw_parts(data as *const u8, len as usize) };
            match (derivation.derive)(vanilla) {
                Ok(edited) => {
                    append_autoload_debug(format_args!(
                        "{tag}: derived 02_990 GFX in={} out={} fnv=0x{:016x}",
                        vanilla.len(),
                        edited.len(),
                        er_gfx::fnv1a64(&edited)
                    ));
                    derivation.cache.get_or_init(|| edited)
                }
                Err(error) => return fail(format_args!("{error}")),
            }
        }
    };
    unsafe {
        core::ptr::write(
            (file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) as *mut usize,
            edited.as_ptr() as usize,
        );
        core::ptr::write(
            (file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) as *mut u32,
            edited.len() as u32,
        );
        core::ptr::write((file + SCALEFORM_MEMORY_FILE_CURSOR_OFFSET) as *mut u32, 0);
    }
    derivation.serves.fetch_add(1, Ordering::SeqCst);
    true
}

/// Inline `02_990_textinput` over the save picker's CurrentPath field. Gated by the path editor's
/// own cache key at the file-open observer, so ordinary game text inputs retain vanilla geometry.
pub(crate) unsafe fn text_input_02_990_swap_to_inline(base: usize, file: usize) -> bool {
    unsafe {
        text_input_02_990_swap(
            base,
            file,
            &TextInput02990Derivation {
                cache: &TEXT_INPUT_02_990_RUNTIME_EDITED,
                serves: &TEXT_INPUT_02_990_RUNTIME_SERVES,
                failures: &TEXT_INPUT_02_990_RUNTIME_FAILURES,
                tag: "save-picker-path",
                derive: |vanilla| {
                    er_gfx::text_input_02_990::inline_current_path_editor(vanilla)
                        .map_err(|error| error.to_string())
                },
            },
        )
    }
}

/// Centre `02_990_textinput` over the Quit tab for the **Load Build from URL** link field, with the
/// movie's own backing plate and frame art kept and widened to hold a planner link.
///
/// The field belongs to a cloned row, so the whole derivation goes with the rows.
#[cfg(feature = "quit-rows")]
pub(crate) unsafe fn text_input_02_990_swap_to_build_url(base: usize, file: usize) -> bool {
    unsafe {
        text_input_02_990_swap(
            base,
            file,
            &TextInput02990Derivation {
                cache: &BUILD_URL_02_990_RUNTIME_EDITED,
                serves: &BUILD_URL_02_990_RUNTIME_SERVES,
                failures: &BUILD_URL_02_990_RUNTIME_FAILURES,
                tag: "system-quit-build-url",
                derive: |vanilla| {
                    er_gfx::build_url_02_990::centered_build_url_editor(vanilla)
                        .map_err(|error| error.to_string())
                        // A derivation that lost the dim shows up as a counter.
                        .and_then(crate::attest_derived_build_url_backdrop)
                },
            },
        )
    }
}

/// Five-button `02_040_optionsetting` runtime edit for System->Quit, derived from the game's own
/// vanilla payload with no external GFx input, and cached for the process lifetime so the native
/// MemoryFile's data pointer stays valid.
#[cfg(feature = "quit-rows")]
pub(crate) unsafe fn options_02_040_quit6_swap_to_edited(base: usize, file: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if file == 0 || file == null || file == HOOK_ORIGINAL_UNSET {
        return false;
    }
    let fail = |reason: core::fmt::Arguments<'_>| {
        OPTIONS_02_040_QUIT6_RUNTIME_FAILURES.fetch_add(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "system-quit-gfx: 02_040 quit6 runtime edit FAIL-CLOSED (serving native vanilla): {reason}"
        ));
        false
    };
    let vtable = unsafe { safe_read_usize(file) }.unwrap_or(0);
    if vtable
        != er_game_base::mem::game_data_addr(
            base,
            SCALEFORM_MEMORY_FILE_VTABLE_RVA,
            "SCALEFORM_MEMORY_FILE_VTABLE_RVA",
        )
    {
        return fail(format_args!(
            "unexpected file vtable 0x{vtable:x} (want MemoryFile 0x{:x})",
            er_game_base::mem::game_data_addr(
                base,
                SCALEFORM_MEMORY_FILE_VTABLE_RVA,
                "SCALEFORM_MEMORY_FILE_VTABLE_RVA"
            )
        ));
    }
    let edited = match OPTIONS_02_040_QUIT6_RUNTIME_EDITED.get() {
        Some(cached) => cached,
        None => {
            let data =
                unsafe { safe_read_usize(file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) }.unwrap_or(0);
            let len =
                unsafe { safe_read_i32(file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) }.unwrap_or(0);
            if data == 0 || data == null || !(64..=0x0100_0000).contains(&len) {
                return fail(format_args!(
                    "implausible payload data=0x{data:x} len={len}"
                ));
            }
            let len = len as usize;
            let magic_ok = unsafe { safe_read_u8(data) } == Some(b'G')
                && unsafe { safe_read_u8(data + 1) } == Some(b'F')
                && unsafe { safe_read_u8(data + 2) } == Some(b'X')
                && unsafe { safe_read_u8(data + len - 1) }.is_some();
            if !magic_ok {
                return fail(format_args!(
                    "payload at 0x{data:x} len={len} is unreadable or not GFX-magic"
                ));
            }
            let vanilla = unsafe { core::slice::from_raw_parts(data as *const u8, len) };
            let known = er_gfx::options_02_040::is_known_vanilla_win(vanilla);
            match er_gfx::options_02_040::quit6(vanilla) {
                Ok(out) => {
                    let out_fnv = er_gfx::fnv1a64(&out);
                    // `known_vanilla` is false here: the `er_gfx` fingerprint is of the unpacked
                    // file, and the loader's payload is 9 bytes longer, so the output is never
                    // compared against its golden hash. This line logs the runtime length and fnv
                    // to pin as a second accepted fingerprint.
                    let in_fnv = er_gfx::fnv1a64(vanilla);
                    append_autoload_debug(format_args!(
                        "system-quit-gfx: 02_040 quit6 runtime edit derived in={len} in_fnv=0x{in_fnv:016x} out={} known_vanilla={known} out_fnv=0x{out_fnv:016x}",
                        out.len()
                    ));
                    OPTIONS_02_040_QUIT6_RUNTIME_EDITED.get_or_init(|| out)
                }
                Err(err) => {
                    return fail(format_args!("in={len} known_vanilla={known}: {err}"));
                }
            }
        }
    };
    unsafe {
        core::ptr::write(
            (file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) as *mut usize,
            edited.as_ptr() as usize,
        );
        core::ptr::write(
            (file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) as *mut u32,
            edited.len() as u32,
        );
        core::ptr::write((file + SCALEFORM_MEMORY_FILE_CURSOR_OFFSET) as *mut u32, 0);
    }
    OPTIONS_02_040_QUIT6_RUNTIME_SERVES.fetch_add(1, Ordering::SeqCst);
    true
}

/// Union-shaped, not game-shaped: `er-armament-icons` detours this prologue too, and both DLLs chain
/// through this DLL's instance via the `er_effects_union_register_2720` export (see
/// `install_title_menu_resource_acquire_observer_hook`). The union ABI is four `usize` args; the
/// game passes three, so the fourth is ignored and `flags` is narrowed back to the game's `u32`.
pub(crate) unsafe extern "system" fn title_scaleform_file_open_observer_hook(
    loader: usize,
    url: usize,
    flags_reg: usize,
    _unused: usize,
) -> usize {
    let flags = flags_reg as u32;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let hit = TITLE_SCALEFORM_FILE_OPEN_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    let caller_rva = trace_first_game_caller_rva();
    TITLE_SCALEFORM_FILE_OPEN_LAST_LOADER.store(loader, Ordering::SeqCst);
    TITLE_SCALEFORM_FILE_OPEN_LAST_URL_PTR.store(url, Ordering::SeqCst);
    TITLE_SCALEFORM_FILE_OPEN_LAST_FLAGS.store(flags as usize, Ordering::SeqCst);
    TITLE_SCALEFORM_FILE_OPEN_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    let is_title_logo = unsafe { bounded_ascii_contains(url, b"05_001_title_logo") }
        || unsafe { bounded_ascii_contains(url, b"05_001_title") };
    let is_title_05_000 = unsafe { bounded_ascii_contains(url, b"05_000_title") };
    let is_profile_05_010 = unsafe { bounded_ascii_contains(url, b"05_010_profileselect") };
    let is_options_02_040 = unsafe { bounded_ascii_contains(url, b"02_040_optionsetting") };
    let is_path_editor_02_990 =
        unsafe { bounded_ascii_contains(url, b"02_990_textinput_patheditor") }
            || unsafe { bounded_ascii_contains(url, b"02_990_TextInput_PathEditor") };
    // The System>Quit link field's own key (see `BUILD_URL_02_990_RUNTIME_EDITED`).
    let is_build_url_02_990 = unsafe { bounded_ascii_contains(url, b"02_990_textinput_buildurl") }
        || unsafe { bounded_ascii_contains(url, b"02_990_TextInput_BuildUrl") };

    let base = game_module_base().unwrap_or(null);
    let mut memory_replacement = false;
    // Label only: every movie is derived in place from the game's own payload; the DLL constructs
    // no Scaleform MemoryFile of its own.
    let memory_label = if is_title_logo {
        "05_001_title_logo"
    } else if is_title_05_000 {
        "05_000_title"
    } else if is_profile_05_010 {
        "05_010_profileselect"
    } else if is_options_02_040 {
        "02_040_optionsetting"
    } else if is_path_editor_02_990 {
        "02_990_textinput_patheditor"
    } else if is_build_url_02_990 {
        "02_990_textinput_buildurl"
    } else {
        ""
    };
    let orig = TITLE_SCALEFORM_FILE_OPEN_ORIG.load(Ordering::SeqCst);
    let ret = if base != null {
        if orig != null && orig != HOOK_ORIGINAL_UNSET {
            // The union signature: the slot holds the game trampoline (3 args) or a 4-arg chained
            // handler.
            let f: crate::mh::UnionFn = unsafe { std::mem::transmute(orig) };
            // A custom cache key forces a fresh Scaleform load; only that key's file-open is
            // redirected to the canonical movie, leaving the game's shared 02_990 entry untouched.
            let open_url = if is_path_editor_02_990 || is_build_url_02_990 {
                TEXT_INPUT_02_990_CANONICAL_URL.as_ptr() as usize
            } else {
                url
            };
            let native = unsafe { f(loader, open_url, flags as usize, 0) };
            if is_profile_05_010 && PROFILE_05_010_RUNTIME_EDIT_ARMED.load(Ordering::SeqCst) != 0 {
                memory_replacement = unsafe { profile_05_010_swap_to_edited(base, native) };
            }
            // System>Quit six-cell grid, behind `quit-rows` because the cells hold cloned rows. The
            // `er_gfx::options_02_040::quit6` deriver refuses input it already edited, so without
            // rows the panel stays vanilla for a standalone rows shell to widen.
            #[cfg(feature = "quit-rows")]
            if is_options_02_040 {
                memory_replacement = unsafe { options_02_040_quit6_swap_to_edited(base, native) };
            }
            if is_path_editor_02_990 {
                memory_replacement = unsafe { text_input_02_990_swap_to_inline(base, native) };
            }
            #[cfg(feature = "quit-rows")]
            if is_build_url_02_990 {
                memory_replacement = unsafe { text_input_02_990_swap_to_build_url(base, native) };
            }
            native
        } else {
            null
        }
    } else if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let f: crate::mh::UnionFn = unsafe { std::mem::transmute(orig) };
        unsafe { f(loader, url, flags as usize, 0) }
    } else {
        null
    };
    let ret_vtable = if ret != null && ret != HOOK_ORIGINAL_UNSET {
        unsafe { safe_read_usize(ret) }.unwrap_or(null)
    } else {
        null
    };
    TITLE_SCALEFORM_FILE_OPEN_LAST_RET.store(ret, Ordering::SeqCst);
    TITLE_SCALEFORM_FILE_OPEN_LAST_RET_VTABLE.store(ret_vtable, Ordering::SeqCst);

    // Capture the game's menu font (font:/<locale>/font.gfx) for our loading-screen stats text (read-only
    // copy of the file's own GFX payload). Observe-only, one-shot.
    if base != null
        && (unsafe { bounded_ascii_contains(url, b"font.gfx") }
            || unsafe { bounded_ascii_contains(url, b"font.swf") })
    {
        unsafe { capture_menu_font_gfx(base, ret) };
    }

    if is_title_logo
        || is_title_05_000
        || is_profile_05_010
        || is_options_02_040
        || is_path_editor_02_990
        || is_build_url_02_990
    {
        let logo_hit = if is_title_logo {
            TITLE_SCALEFORM_FILE_OPEN_LOGO_HITS.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            0
        };
        let mut name = [0u8; 128];
        let name_len = unsafe { copy_ascii_preview(url, &mut name) };
        let name = core::str::from_utf8(&name[..name_len]).unwrap_or("?");
        append_autoload_debug(format_args!(
            "title-resource-observer: Scaleform file-open title-memory label={memory_label} logo_hit={logo_hit} total={hit} loader=0x{loader:x} url=0x{url:x} '{name}' redirected_to_canonical_02_990={} flags=0x{flags:x} ret=0x{ret:x} ret_vtable=0x{ret_vtable:x} caller_rva=0x{caller_rva:x} memory_replacement={memory_replacement}",
            is_path_editor_02_990 || is_build_url_02_990
        ));
    } else if hit <= 24 {
        let mut name = [0u8; 96];
        let name_len = unsafe { copy_ascii_preview(url, &mut name) };
        let name = core::str::from_utf8(&name[..name_len]).unwrap_or("?");
        append_autoload_debug(format_args!(
            "title-resource-observer: Scaleform file-open sample total={hit} url='{name}' flags=0x{flags:x} ret=0x{ret:x} ret_vtable=0x{ret_vtable:x} caller_rva=0x{caller_rva:x}"
        ));
    }
    ret
}

pub(crate) unsafe extern "system" fn title_scaleform_resource_ctor_observer_hook(
    out_resource: usize,
    loader_data: usize,
    file_type: u32,
    url: usize,
    file_obj: usize,
    external_flag: u8,
    heap_arg: usize,
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let hit = TITLE_SCALEFORM_RESOURCE_CTOR_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    let caller_rva = trace_first_game_caller_rva();
    TITLE_SCALEFORM_RESOURCE_CTOR_LAST_OUT.store(out_resource, Ordering::SeqCst);
    TITLE_SCALEFORM_RESOURCE_CTOR_LAST_URL_PTR.store(url, Ordering::SeqCst);
    TITLE_SCALEFORM_RESOURCE_CTOR_LAST_FILE.store(file_obj, Ordering::SeqCst);
    TITLE_SCALEFORM_RESOURCE_CTOR_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    let is_title_logo = unsafe { bounded_ascii_contains(url, b"05_001_title_logo") }
        || unsafe { bounded_ascii_contains(url, b"05_001_title") };

    let orig = TITLE_SCALEFORM_RESOURCE_CTOR_ORIG.load(Ordering::SeqCst);
    let ret = if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize, usize, u32, usize, usize, u8, usize) -> usize =
            unsafe { std::mem::transmute(orig) };
        unsafe {
            f(
                out_resource,
                loader_data,
                file_type,
                url,
                file_obj,
                external_flag,
                heap_arg,
            )
        }
    } else {
        null
    };
    let movie_data = if ret != null && ret != HOOK_ORIGINAL_UNSET {
        unsafe { safe_read_usize(ret + 0x40) }.unwrap_or(null)
    } else {
        null
    };
    TITLE_SCALEFORM_RESOURCE_CTOR_LAST_RET.store(ret, Ordering::SeqCst);
    TITLE_SCALEFORM_RESOURCE_CTOR_LAST_MOVIE_DATA.store(movie_data, Ordering::SeqCst);

    if is_title_logo {
        let logo_hit = TITLE_SCALEFORM_RESOURCE_CTOR_LOGO_HITS.fetch_add(1, Ordering::SeqCst) + 1;
        let mut name = [0u8; 128];
        let name_len = unsafe { copy_ascii_preview(url, &mut name) };
        let name = core::str::from_utf8(&name[..name_len]).unwrap_or("?");
        append_autoload_debug(format_args!(
            "title-resource-observer: Scaleform resource-ctor title-logo hit={logo_hit} total={hit} out=0x{out_resource:x} url=0x{url:x} '{name}' file=0x{file_obj:x} file_type={file_type} external_flag={external_flag} ret=0x{ret:x} movie_data=0x{movie_data:x} caller_rva=0x{caller_rva:x}; observe-only"
        ));
    } else if hit <= 24 {
        let mut name = [0u8; 96];
        let name_len = unsafe { copy_ascii_preview(url, &mut name) };
        let name = core::str::from_utf8(&name[..name_len]).unwrap_or("?");
        append_autoload_debug(format_args!(
            "title-resource-observer: Scaleform resource-ctor sample total={hit} url='{name}' file=0x{file_obj:x} file_type={file_type} ret=0x{ret:x} movie_data=0x{movie_data:x} caller_rva=0x{caller_rva:x}"
        ));
    }
    ret
}
