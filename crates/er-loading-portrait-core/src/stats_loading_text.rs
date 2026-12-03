use crate::prelude::*;

// === Loading-screen player-stats text ============================================================
//
// The native loading tips and "press to advance" key guide are suppressed, and the local
// character's stats are drawn over the head in the Present overlay with the game's own menu font
// (`er_gfx::raster::RasterFont`). The line format and CPU raster live in the host-tested
// `stats_lines`; this module wires the font capture, the stats read and the composite.

// --- Game menu font: captured at runtime from the game's own Scaleform file-open, or from an env
// --- diagnostic .gfx on disk. Nothing is embedded (per the no-game-derived-binaries rule).
/// Raw captured `font.gfx` bytes (copied out of the game's Scaleform MemoryFile in the file-open hook).
static MENU_FONT_GFX_CAPTURED: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
/// The parsed, cached menu font (built once from the captured `font.gfx` bytes).
static MENU_FONT_RASTER: std::sync::OnceLock<er_gfx::raster::RasterFont> =
    std::sync::OnceLock::new();

/// Capture the game's menu font from the Scaleform file-open hook. Reads the returned MemoryFile's raw
/// GFX payload (same guarded read `title_05_000_swap_to_stripped` uses) and stores a copy (never retains
/// the game pointer). Called for any file-open whose URL looks like the menu font; one-shot.
///
/// # Safety
///
/// `base` must be the running `eldenring.exe` image base (the vtable check is
/// `base + SCALEFORM_MEMORY_FILE_VTABLE_RVA`). The header reads are guarded, but the payload (up to
/// 64 MiB) is copied with one unguarded `slice::from_raw_parts`, so call only from the Scaleform
/// file-open hook while the game's `MemoryFile` is alive.
pub unsafe fn capture_menu_font_gfx(base: usize, file: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if MENU_FONT_GFX_CAPTURED.get().is_some()
        || base == 0
        || base == null
        || file == 0
        || file == null
    {
        return;
    }
    let vtable = unsafe { safe_read_usize(file) }.unwrap_or(0);
    if vtable
        != er_game_base::mem::game_data_addr(
            base,
            SCALEFORM_MEMORY_FILE_VTABLE_RVA,
            "SCALEFORM_MEMORY_FILE_VTABLE_RVA",
        )
    {
        return;
    }
    let data = unsafe { safe_read_usize(file + SCALEFORM_MEMORY_FILE_DATA_OFFSET) }.unwrap_or(0);
    let len = unsafe { safe_read_i32(file + SCALEFORM_MEMORY_FILE_LEN_OFFSET) }.unwrap_or(0);
    if data == 0 || !(8..=64 * 1024 * 1024).contains(&len) {
        return;
    }
    // Probe magic + both ends through the guarded reader before touching the range.
    let magic = unsafe { safe_read_u8(data) }.unwrap_or(0);
    let last = unsafe { safe_read_u8(data + len as usize - 1) };
    if magic != b'G' || last.is_none() {
        return;
    }
    let bytes = unsafe { core::slice::from_raw_parts(data as *const u8, len as usize) }.to_vec();
    if !bytes.starts_with(b"GFX") {
        return;
    }
    let n = bytes.len();
    let _ = MENU_FONT_GFX_CAPTURED.set(bytes);
    append_autoload_debug(format_args!(
        "stats-text: captured menu font gfx from file-open ({n} bytes); will parse a DefineFont3"
    ));
}

/// The game's menu font, parsed + cached from the runtime file-open capture of `font.gfx`. `None` until
/// the capture has happened and the font parses (product path only -- no env crutch).
pub fn menu_font() -> Option<&'static er_gfx::raster::RasterFont> {
    if let Some(f) = MENU_FONT_RASTER.get() {
        return Some(f);
    }
    let bytes = MENU_FONT_GFX_CAPTURED.get()?;
    let font = build_menu_font_from_gfx(bytes)?;
    let _ = MENU_FONT_RASTER.set(font);
    append_autoload_debug(format_args!(
        "stats-text: menu font parsed from CAPTURED font.gfx ({} glyphs)",
        MENU_FONT_RASTER.get().map(|f| f.glyph_count()).unwrap_or(0)
    ));
    MENU_FONT_RASTER.get()
}

/// Read the local character's stats for the loading screen. `None` if GameDataMan is not up. Prefers
/// sources valid pre-load; guards every read.
///
/// # Safety
///
/// Every game access is guarded. Game thread only: the save deserialize rewrites these values, and
/// another thread reads a torn mix of the outgoing and incoming character.
pub unsafe fn read_loading_screen_stats() -> Option<LoadingScreenStats> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let gdm = game_data_man_ptr_or_null();
    if !valid(gdm) {
        return None;
    }
    // The slot the portrait targets: during a switch, ac0 names the old character until the
    // deserialize flips it, while SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT names the one loading.
    let sel = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
    // Nothing named a slot => draw nothing (user directive 2026-09-04). There is no scan-for-a-
    // plausible-slot arm any more: the panel renders a character only when a real channel -- the
    // switch selection, this window's committed portrait target, or the configured autoload --
    // names one. Drawing under "PREPARING SAVE" is a claim about what is being prepared, and the
    // panel has no business making that claim from a guess.
    let slot = match crate::portrait_identity::loading_screen_stats_slot_source(
        sel,
        portrait_loaded_slot_confirmed(),
        configured_autoload_slot(),
        TITLE_PROFILE_SLOT_COUNT as i32,
    ) {
        Some(
            crate::portrait_identity::StatsSlotSource::SwitchSelection(slot)
            | crate::portrait_identity::StatsSlotSource::PortraitWindow(slot)
            | crate::portrait_identity::StatsSlotSource::ConfiguredAutoload(slot),
        ) => slot,
        None => return None,
    };
    let slot_u = if (0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&slot) {
        slot as usize
    } else {
        return None;
    };
    // ProfileSummary record: name / level (populated before the load).
    let summary = unsafe { safe_read_usize(gdm + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(0);
    if !valid(summary) {
        return None;
    }
    let rec = profile_summary_record_address(summary, slot_u);
    let (units, len) = unsafe { read_utf16_name_units(rec) };
    let record_name = String::from_utf16_lossy(&units[..len]);
    let record_level = unsafe { safe_read_i32(rec + PROFILE_SUMMARY_LEVEL_OFFSET) }.unwrap_or(0);
    let map = unsafe { safe_read_i32(rec + PROFILE_SUMMARY_MAP_OFFSET) }.unwrap_or(0);
    // Name and level from the slot body, not the record: `CS::ProfileSummary::Deserialize` fills
    // the record from the container's `USER_DATA010`, which can disagree with the body (measured
    // 2026-09-03, 6 of 10 slots, e.g. body 'Hero' lvl 7 vs `USER_DATA010` 'Vagabond' lvl 9). The
    // record still gates the read, and a slot with no body cache falls back to it.
    let name = profile_slot_name(slot).unwrap_or_else(|| record_name.clone());
    let level = profile_slot_level(slot).unwrap_or(record_level);
    // The record must be a character before any of it is rendered: the save picker stages its
    // browse rows into these records (see `profile_record_character_verdict`). Draw nothing
    // otherwise; the counter tells that blank from the feature being off.
    let verdict =
        crate::portrait_identity::profile_record_character_verdict(&record_name, record_level, map);
    if !verdict.is_character() {
        let n = STATS_RECORD_NOT_A_CHARACTER.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= 4 || n.is_power_of_two() {
            append_autoload_debug(format_args!(
                "stats-text: DECLINED slot {slot_u} -- its live ProfileSummary record is not a character ({}) name={record_name:?} level={record_level} map=0x{map:08x} #{n}; drawing nothing rather than a wrong panel",
                verdict.tag()
            ));
        }
        return None;
    }
    // Live PlayerGameData only if it provably holds the loading slot's character: before the save
    // deserializes it is the default level-9 template (name empty, stats [15,10,11,14,13,9,9,7]).
    // Ownership = identical non-empty name and level to the slot's ProfileSummary record.
    let pgd = unsafe { safe_read_usize(gdm + GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET) }
        .filter(|&p| valid(p));
    let pgd_validated = pgd.filter(|&pgd| {
        let (ln, ll) = unsafe { read_utf16_name_units(pgd + PGD_NAME_9C_OFFSET) };
        let pgd_level = unsafe { safe_read_i32(pgd + PGD_LEVEL_68_OFFSET) }.unwrap_or(0);
        ll > 0 && pgd_level > 0 && pgd_level == level && String::from_utf16_lossy(&ln[..ll]) == name
    });
    let (attributes, max_hp, max_fp, max_stamina, weapon_level, attr_source_live) =
        if let Some(pgd) = pgd_validated {
            let mut a = [0i32; 8];
            for (i, v) in a.iter_mut().enumerate() {
                *v = unsafe { safe_read_i32(pgd + PGD_STAT_BASE_3C_OFFSET + i * 4) }.unwrap_or(0);
            }
            (
                a,
                unsafe { safe_read_i32(pgd + PGD_CURRENT_MAX_HP_14_OFFSET) }.unwrap_or(0) as u32,
                unsafe { safe_read_i32(pgd + PGD_CURRENT_MAX_FP_20_OFFSET) }.unwrap_or(0) as u32,
                unsafe { safe_read_i32(pgd + PGD_CURRENT_MAX_STAMINA_30_OFFSET) }.unwrap_or(0)
                    as u32,
                // Weapon level off the same validated PGD; an implausible byte reads as unknown.
                unsafe { safe_read_u8(pgd + PGD_MATCHING_WEAPON_LEVEL_E2_OFFSET) }
                    .filter(|&v| v <= PGD_MATCHING_WEAPON_LEVEL_MAX),
                true,
            )
        } else {
            let base = game_module_base().unwrap_or(null);
            if valid(base) {
                let _ = unsafe { ensure_profile_slot_stats_cached(base) };
            }
            let attrs = profile_slot_attributes(slot).unwrap_or([0; 8]);
            // Before mount, max vitals come from the slot's serialized PlayerGameData (stored
            // MaxHealth/MaxFP/MaxSP == runtime current_max_*), so the boot screen shows the same
            // panel as live loads. [0,0,0] (`--`) only when the save is unreadable.
            let [hp, fp, stam] = profile_slot_vitals(slot).unwrap_or([0; 3]);
            // The same `.sl2` slot decode as the attributes; `None` renders as `--`. No live
            // fallback: pre-deserialize PlayerGameData is the default template.
            let wl = profile_slot_weapon_level(slot);
            (attrs, hp, fp, stam, wl, false)
        };
    Some(LoadingScreenStats {
        name,
        level,
        attributes,
        max_hp,
        max_fp,
        max_stamina,
        weapon_level,
        attr_source_live,
    })
}

/// The rendered loading-screen stats text, keyed by the exact display `lines` it renders. The game
/// thread rebuilds it whenever the lines differ; the render thread composites it. One mutex guards
/// bitmap and key, so a racing window reset cannot strand a key without its bitmap.
pub struct StatsTextCache {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    /// The exact lines the bitmap renders -- the rebuild key.
    pub lines: Vec<String>,
}
pub static STATS_TEXT_CACHE: std::sync::Mutex<Option<StatsTextCache>> = std::sync::Mutex::new(None);

/// Screen-resolution text bitmap cache for the Present overlay, sized from the backbuffer rather
/// than upscaled with the portrait RT.
struct StatsTextScreenCache {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    lines: Vec<String>,
    screen_max_dim: u32,
    version: usize,
}
static STATS_TEXT_SCREEN_CACHE: std::sync::Mutex<Option<StatsTextScreenCache>> =
    std::sync::Mutex::new(None);
pub use er_telemetry_core::counters::STATS_TEXT_SCREEN_VERSION;

/// Cumulative count of stats reads refused because the slot's record is not a character
/// (telemetry oracle `oracle_stats_record_not_a_character`; never reset).
pub use er_telemetry_core::counters::STATS_RECORD_NOT_A_CHARACTER;
/// Cumulative stats-bitmap build count (telemetry oracle `oracle_stats_text_built`; never reset).
pub use er_telemetry_core::counters::STATS_TEXT_BUILT;
/// `(name, level, live)` of the last logged build: only identity changes log.
static STATS_TEXT_LOGGED: std::sync::Mutex<Option<(String, i32, bool)>> =
    std::sync::Mutex::new(None);

/// Build the stats-text bitmap from the slot's stats + game menu font, into `STATS_TEXT_CACHE`.
/// Keyed by content: rebuilds whenever the loading slot's lines differ from what is rendered (a
/// one-shot latch re-armed with the previous character's PlayerGameData), so a stale bitmap heals
/// as soon as the new slot reads differently. Waits until the font and stats both exist.
///
/// # Safety
///
/// Game thread only, as `read_loading_screen_stats`. No unguarded game access of its own.
pub unsafe fn maybe_build_stats_text() {
    let Some(font) = menu_font() else {
        return;
    };
    let Some(stats) = (unsafe { read_loading_screen_stats() }) else {
        return;
    };
    // Wait for real content (a non-empty name or a real level) before rendering anything.
    if stats.level <= 0 && stats.name.trim().is_empty() {
        return;
    }
    let lines = format_stats_lines(&stats);
    let unchanged = STATS_TEXT_CACHE
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|c| c.lines == lines));
    if unchanged {
        return;
    }
    // The text is composited into the portrait RT and upscaled with it, so the em is a constant
    // fraction of the RT height (shared consts in `stats_lines`). The height is the high dword; the
    // low dword is the display-dependent width.
    let rt_dim = PROFILE_OFFSCREEN_SIZE_HEIGHT as f32;
    let em_px = rt_dim * (STATS_TEXT_EM_PX_AT_REF_RT / STATS_TEXT_REF_RT_DIM);
    let (w, h, rgba) = render_lines_to_rgba(font, &lines, em_px, [238, 228, 202, 255]);
    if w == 0 || h == 0 {
        return;
    }
    if let Ok(mut g) = STATS_TEXT_CACHE.lock() {
        *g = Some(StatsTextCache {
            w,
            h,
            rgba,
            lines: lines.clone(),
        });
    }
    STATS_TEXT_BUILT.fetch_add(1, Ordering::SeqCst);
    let ident = (stats.name.clone(), stats.level, stats.attr_source_live);
    let fresh_ident = STATS_TEXT_LOGGED.lock().ok().is_none_or(|mut g| {
        if g.as_ref() == Some(&ident) {
            false
        } else {
            *g = Some(ident);
            true
        }
    });
    if fresh_ident {
        append_autoload_debug(format_args!(
            "stats-text: built loading-screen stats bitmap {w}x{h} (live={}) lines={:?}",
            stats.attr_source_live, lines
        ));
    }
}

/// A stats-text bitmap rasterized at screen scale, drawn as a second Present-overlay texture. The
/// returned `version` changes only with the lines or the backbuffer scale, so the texture uploads
/// only then.
pub fn stats_text_screen_bitmap(screen_max_dim: u32) -> Option<(u32, u32, Vec<u8>, usize)> {
    if screen_max_dim == 0 {
        return None;
    }
    let lines = STATS_TEXT_CACHE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|c| c.lines.clone()))?;
    if lines.is_empty() {
        return None;
    }
    if let Some(cached) = STATS_TEXT_SCREEN_CACHE.lock().ok().and_then(|g| {
        g.as_ref()
            .filter(|c| c.screen_max_dim == screen_max_dim && c.lines == lines)
            .map(|c| (c.w, c.h, c.rgba.clone(), c.version))
    }) {
        return Some(cached);
    }
    let font = menu_font()?;
    // Same shared em-sizing consts as the RT build (`stats_lines`): one em everywhere.
    let em_px = screen_max_dim as f32 * (STATS_TEXT_EM_PX_AT_REF_RT / STATS_TEXT_REF_RT_DIM);
    let (w, h, rgba) = render_lines_to_rgba(font, &lines, em_px, [238, 228, 202, 255]);
    if w == 0 || h == 0 {
        return None;
    }
    let version = STATS_TEXT_SCREEN_VERSION.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut g) = STATS_TEXT_SCREEN_CACHE.lock() {
        *g = Some(StatsTextScreenCache {
            w,
            h,
            rgba: rgba.clone(),
            lines,
            screen_max_dim,
            version,
        });
    }
    Some((w, h, rgba, version))
}

/// True once `maybe_build_stats_text` has produced lines: the native overlay's composite gate,
/// cheaper than the screen-scale raster.
pub fn stats_text_available() -> bool {
    STATS_TEXT_CACHE
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|c| !c.lines.is_empty()))
}

/// Reset the per-load stats-text cache so the next load starts from a clean (no-text) frame and its
/// first build logs. Correctness rests on the content key, not this reset. `STATS_TEXT_BUILT` is
/// cumulative and not reset.
pub fn stats_text_window_reset() {
    if let Ok(mut g) = STATS_TEXT_CACHE.lock() {
        *g = None;
    }
    if let Ok(mut g) = STATS_TEXT_SCREEN_CACHE.lock() {
        *g = None;
    }
    if let Ok(mut g) = STATS_TEXT_LOGGED.lock() {
        *g = None;
    }
}

/// Tip-refresh detour: No-OP the original so the native tip title/body are never
/// set and the `Main` tip clip stays faded out -- our overlay player-stats text owns the tip region. Only
/// active while our loading portrait path is enabled; otherwise it calls through so vanilla tips render.
///
/// # Safety
///
/// MinHook detour over the knowledge-tip refresh; only the patched call site may enter it.
/// `KNOWLEDGE_TIP_REFRESH_ORIG` must hold this detour's trampoline. The text-handle blanking goes
/// through the game's SetText core (a stale handle is a no-op) but assumes `this` is the tip window.
pub unsafe extern "system" fn knowledge_tip_refresh_hook(this: usize) {
    let orig = KNOWLEDGE_TIP_REFRESH_ORIG.load(Ordering::SeqCst);
    if orig != TITLE_OWNER_SCAN_START_ADDRESS && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(orig) };
        unsafe { f(this) };
    }
    if !portrait_overlay_enabled() {
        return;
    }
    // After the movie set the tip, blank the title and body handles.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let null = TITLE_OWNER_SCAN_START_ADDRESS;
        let Ok(base) = game_module_base() else {
            return;
        };
        if base == 0 || base == null || this == 0 || this == null {
            return;
        }
        let Ok(settext_addr) =
            er_game_base::mem::game_rva_named(PROFILE_SETTEXT_RVA as u32, "PROFILE_SETTEXT_RVA")
        else {
            return;
        };
        let settext: unsafe extern "system" fn(usize, usize) =
            unsafe { std::mem::transmute(settext_addr) };
        let empty = [0u16; 1];
        unsafe {
            settext(
                this + KNOWLEDGE_TIP_TITLE_HANDLE_OFFSET,
                empty.as_ptr() as usize,
            );
            settext(
                this + KNOWLEDGE_TIP_BODY_HANDLE_OFFSET,
                empty.as_ptr() as usize,
            );
        }
    }));
    KNOWLEDGE_TIP_SUPPRESSED_HITS.fetch_add(1, Ordering::SeqCst);
}

/// Tip-advance "enabled"-predicate detour: while our loading portrait
/// path is active, report the advance action as disabled (return 0). The base `MenuWindow::Update`
/// trigger loop then never fires the advance press (the press is a true no-op -- the action's only body
/// is `gotoAndPlay('FadeOut')`, whose downstream tip-refresh we already blank), and the per-update
/// keyguide composer drops the action from the keyguide list, so the "press [button] to advance" prompt
/// never renders. Calls through when the portrait path is off so vanilla tips keep keyguide + press.
///
/// # Safety
///
/// MinHook detour over the tip-advance enabled predicate; only the patched call site may enter it.
/// `KNOWLEDGE_TIP_ADVANCE_ENABLED_ORIG` must hold this detour's trampoline. `functor` is touched only
/// by the original, on the pass-through path.
pub unsafe extern "system" fn knowledge_tip_advance_enabled_hook(functor: usize) -> u8 {
    if portrait_overlay_enabled() {
        KNOWLEDGE_TIP_ADVANCE_SUPPRESSED_HITS.fetch_add(1, Ordering::SeqCst);
        return 0;
    }
    let orig = KNOWLEDGE_TIP_ADVANCE_ENABLED_ORIG.load(Ordering::SeqCst);
    if orig != TITLE_OWNER_SCAN_START_ADDRESS && orig != HOOK_ORIGINAL_UNSET {
        let f: unsafe extern "system" fn(usize) -> u8 = unsafe { std::mem::transmute(orig) };
        return unsafe { f(functor) };
    }
    0
}

/// Install the tip-suppression detours on `CS::KnowledgeLoadingScreen`: the tip-refresh no-op (native
/// tip title/body stay blank) and the tip-advance enabled-predicate force-false (keyguide hidden + the
/// advance press inert). One-shot; installed alongside the now-loading observer hooks, before the
/// widget ctor runs.
pub fn install_tip_suppression_hook() {
    if KNOWLEDGE_TIP_REFRESH_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "stats-text: tip-suppression MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    // Two independent detours: a refusal of one is logged and does not take the other with it.
    let refresh_target = match game_rva(KNOWLEDGE_TIP_REFRESH_RVA as u32) {
        Ok(addr) => Some(addr),
        Err(_) => {
            append_autoload_debug(format_args!(
                "stats-text: REFUSED tip-suppression -- rva 0x{KNOWLEDGE_TIP_REFRESH_RVA:x} was measured on another build than the running one; the tip-advance detour is unaffected"
            ));
            None
        }
    };
    let mut refresh_queued = false;
    if let Some(target) = refresh_target {
        match unsafe {
            MhHook::new(
                target as *mut c_void,
                knowledge_tip_refresh_hook as *mut c_void,
            )
        } {
            Ok(hook) => {
                KNOWLEDGE_TIP_REFRESH_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
                if unsafe { hook.queue_enable() }.is_err() {
                    append_autoload_debug(format_args!(
                        "stats-text: tip-suppression queue_enable failed for 0x{target:x}"
                    ));
                    KNOWLEDGE_TIP_REFRESH_ORIG.store(0, Ordering::SeqCst);
                } else {
                    refresh_queued = true;
                }
                // Dropping the handle does not uninstall: `MhHook` has no `Drop`.
            }
            Err(status) => {
                append_autoload_debug(format_args!(
                    "stats-text: tip-suppression MhHook::new failed: {status:?}"
                ));
            }
        }
    }
    // The advance predicate; its failure leaves tips blank but the keyguide visible.
    let mut advance_target = 0usize;
    if let Ok(target2) = game_rva_for_hook(KNOWLEDGE_TIP_ADVANCE_ENABLED_RVA as u32) {
        match unsafe {
            MhHook::new(
                target2 as *mut c_void,
                knowledge_tip_advance_enabled_hook as *mut c_void,
            )
        } {
            Ok(hook) => {
                KNOWLEDGE_TIP_ADVANCE_ENABLED_ORIG
                    .store(hook.trampoline() as usize, Ordering::SeqCst);
                if unsafe { hook.queue_enable() }.is_ok() {
                    advance_target = target2;
                    // Dropping the handle does not uninstall: `MhHook` has no `Drop`.
                } else {
                    append_autoload_debug(format_args!(
                        "stats-text: tip-advance queue_enable failed for 0x{target2:x}"
                    ));
                }
            }
            Err(status) => {
                append_autoload_debug(format_args!(
                    "stats-text: tip-advance MhHook::new failed: {status:?}"
                ));
            }
        }
    }
    if !refresh_queued && advance_target == 0 {
        append_autoload_debug(format_args!(
            "stats-text: NOTHING ARMED -- neither the tip-suppression nor the tip-advance detour \
             queued; native tips keep rotating this run"
        ));
        return;
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            if refresh_queued {
                KNOWLEDGE_TIP_REFRESH_INSTALLED.store(1, Ordering::SeqCst);
            }
            if advance_target != 0 {
                KNOWLEDGE_TIP_ADVANCE_ENABLED_INSTALLED.store(1, Ordering::SeqCst);
            }
            append_autoload_debug(format_args!(
                "stats-text: tip-suppression detour {refresh_target:x?} + advance-disable 0x{advance_target:x} (None/0 = refused for this build; native tips + keyguide -> our stats text)"
            ));
        }
        status => append_autoload_debug(format_args!(
            "stats-text: tip-suppression MH_ApplyQueued failed: {status:?}"
        )),
    }
}

/// A tightly-packed RGBA8 source image: the pixel bytes together with the width/height they are
/// laid out for, kept together so they cannot be passed out of step.
pub struct Rgba8Src<'a> {
    pub px: &'a [u8],
    pub w: u32,
    pub h: u32,
}

/// Alpha-blend tightly-packed RGBA8 `src` over `dst` (`dw`x`dh`) at top-left `(x0, y0)`
/// (`src.a`/`1-src.a`). Clips to `dst`. Used to lay the rendered stats text over the head/backbuffer.
pub fn blend_rgba_over(dst: &mut [u8], dw: u32, dh: u32, src: Rgba8Src<'_>, x0: i32, y0: i32) {
    let Rgba8Src {
        px: src,
        w: sw,
        h: sh,
    } = src;
    for sy in 0..sh as i32 {
        let dy = y0 + sy;
        if dy < 0 || dy >= dh as i32 {
            continue;
        }
        for sx in 0..sw as i32 {
            let dx = x0 + sx;
            if dx < 0 || dx >= dw as i32 {
                continue;
            }
            let so = ((sy as usize) * (sw as usize) + sx as usize) * 4;
            let a = src[so + 3] as u32;
            if a == 0 {
                continue;
            }
            let dofs = ((dy as usize) * (dw as usize) + dx as usize) * 4;
            if a == 255 {
                dst[dofs..dofs + 4].copy_from_slice(&src[so..so + 4]);
                continue;
            }
            let ia = 255 - a;
            for c in 0..3 {
                dst[dofs + c] = ((src[so + c] as u32 * a + dst[dofs + c] as u32 * ia) / 255) as u8;
            }
            dst[dofs + 3] = 255.min(a + (dst[dofs + 3] as u32 * ia) / 255) as u8;
        }
    }
}
