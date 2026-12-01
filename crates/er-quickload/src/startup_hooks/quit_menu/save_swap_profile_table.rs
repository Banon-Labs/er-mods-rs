use super::*;

pub(crate) unsafe fn system_quit_apply_foreign_profile_summary_preview(
    base: usize,
    bytes: &[u8],
) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let summary = unsafe { system_quit_profile_summary_ptr() };
    if summary == null {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: cannot preview replacement save -- live ProfileSummary unavailable"
        ));
        return 0;
    }
    // Taken fresh on every preview: the ProfileSummary allocation is reused across save containers,
    // so a reused snapshot would restore another container's records. The picker's browse-row
    // labels may be in the live allocation now, and this image is the template for slots the writer
    // cannot source, so the picker's own snapshot of the game's records is preferred when live.
    let summary_snapshot = {
        let mut st = system_quit_save_swap_lock();
        let from_rows = st.rows_staged
            && st.rows_summary_ptr == summary
            && st.rows_snapshot.len() == PROFILE_SUMMARY_TOTAL_BYTES;
        let snapshot = if from_rows {
            st.rows_snapshot.clone()
        } else {
            unsafe {
                core::slice::from_raw_parts(summary as *const u8, PROFILE_SUMMARY_TOTAL_BYTES)
                    .to_vec()
            }
        };
        st.summary_ptr = summary;
        st.summary_snapshot = snapshot.clone();
        snapshot
    };

    let (mask, preview_stats) = unsafe {
        write_profile_summary_records_from_save_bytes(base, summary, &summary_snapshot, bytes)
    };
    if mask != 0 {
        {
            let mut st = system_quit_save_swap_lock();
            st.candidate_slot_mask = mask;
            st.candidate_stats_utf16 = preview_stats;
            st.preview_applied = true;
            // Only on success does the preview take over the backout from the row staging (the
            // writer zeroed all ten records; its snapshot holds the same game records). A preview
            // with no readable slot leaves the picker on screen and the rows restore below.
            st.rows_staged = false;
            st.rows_summary_ptr = 0;
            st.rows_snapshot = Vec::new();
        }
        // Each row's name and attribute line come from `PROFILE_SLOT_*_CACHE`, so the caches must
        // describe the previewed save too; a parse of `bytes`, not a second ~26 MB read.
        let decoded = crate::startup_hooks::loading_cover::load_profile_slot_caches_from_bytes(
            bytes,
            "picker-previewed save",
        );
        let reloads = PROFILE_SLOT_CACHE_PREVIEW_RELOADS.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "system-quit-save-swap: per-slot stats/name caches reloaded from the previewed save ({decoded}/10 slots, reloads={reloads})"
        ));
        PROFILE_STATS_PREVIEW_ROW_CURSOR.store(0, Ordering::SeqCst);
        // The native builder pushes a row per set `saveSlotsStates[slot]`, and the dialog's ctor
        // leaves the cursor on row 0, which may not be this save's character. Applied later by the
        // per-frame `05_010_ProfileSelect` run through `SelectSaveSlot`: the dialog is usually not
        // built yet.
        if let Some(target) = er_quit_menu_core::profile_rows::preview_cursor_slot(mask as u32) {
            SYSTEM_QUIT_PROFILE_SELECT_CURSOR_TARGET_SLOT.store(target, Ordering::SeqCst);
        }
        let refresh: unsafe extern "system" fn() = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(
                    PROFILE_RENDERER_REFRESH_RVA,
                    "PROFILE_RENDERER_REFRESH_RVA",
                ) {
                    Some(address) => address,
                    None => return 0,
                },
            )
        };
        unsafe { refresh() };
    } else {
        // Nothing previewed, but the writer already zeroed all ten records and their occupancy
        // bytes; the picker stays open and needs its rows back.
        unsafe { save_picker_restore_staged_row_records("preview-found-no-slots") };
    }
    mask
}

pub(crate) fn system_quit_save_swap_restore_original_file(
    st: &SystemQuitSaveSwapState,
    reason: &str,
) -> bool {
    if st.path.is_empty() || st.original_bytes.is_empty() {
        return false;
    }
    match fs::write(&st.path, &st.original_bytes) {
        Ok(()) => {
            append_autoload_debug(format_args!(
                "system-quit-save-swap: restored active save file for {reason} path='{}' len={} hash=0x{:016x}",
                st.path,
                st.original_bytes.len(),
                st.original_hash
            ));
            true
        }
        Err(err) => {
            append_autoload_debug(format_args!(
                "system-quit-save-swap: FAILED to restore active save file for {reason} path='{}': {err}",
                st.path
            ));
            false
        }
    }
}

/// Is a foreign save's summary currently on screen (previewed, not yet committed)?
///
/// Decides whose name belongs on slot 0: the transient current-player row is built with slot index
/// 0 (1.16.2 `FUN_1408753f0` -> `FUN_1408759e0(summary, 0, &name, pgd->level)`), but while a
/// foreign save is previewed slot 0 is that save's. The picker's staged browse rows count too: the
/// live records then describe something other than the loaded character.
pub(crate) fn system_quit_foreign_preview_active() -> bool {
    let st = system_quit_save_swap_lock();
    st.rows_staged || (st.preview_applied && !st.committed)
}

/// Put the game's own `CS::ProfileSummary` records back after the in-game save picker wrote its
/// browse-row labels over them. Returns true when a restore was actually performed.
///
/// Never gated on `committed`: a committed foreign preview must survive because the game is about to
/// load it, but browse-row labels describe no character. Gated on `committed`, an earlier
/// cross-file load left later loading screens naming characters `[..] EldenRing` and `[ new ]`
/// (live run 2026-08-29).
///
/// # Safety
///
/// Writes `PROFILE_SUMMARY_TOTAL_BYTES` through a raw pointer, only while the live summary pointer
/// still equals the allocation the snapshot came from (a reallocation in between would be a
/// use-after-free). Menu/game thread only, like every other writer of these records.
pub(crate) unsafe fn save_picker_restore_staged_row_records(reason: &str) -> bool {
    let mut st = system_quit_save_swap_lock();
    if !st.rows_staged {
        return false;
    }
    let live = unsafe { system_quit_profile_summary_ptr() };
    let target = st.rows_summary_ptr;
    let snapshot_len = st.rows_snapshot.len();
    // Unreadable is not gone: `GameDataMan+0x78` reads 0 through the whole clean-title window. The
    // snapshot stays armed for the per-frame sweep.
    if live < 0x10000 {
        let n = SAVE_PICKER_ROW_RECORDS_RESTORE_DEFERRED.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= 2 || n.is_power_of_two() {
            append_autoload_debug(format_args!(
                "save-picker: DEFERRED the staged-row restore for {reason} -- the live ProfileSummary is unreadable (0x{live:x}) #{n}; the snapshot stays armed and the per-frame sweep retries"
            ));
        }
        return false;
    }
    let writable =
        target >= 0x10000 && target == live && snapshot_len == PROFILE_SUMMARY_TOTAL_BYTES;
    if writable {
        unsafe {
            core::ptr::copy_nonoverlapping(
                st.rows_snapshot.as_ptr(),
                target as *mut u8,
                snapshot_len,
            );
        }
    }
    // Consumed written or not: a readable `live` that is not our allocation means that allocation is
    // gone.
    st.rows_staged = false;
    st.rows_summary_ptr = 0;
    st.rows_snapshot = Vec::new();
    drop(st);
    // The preview-only face fingerprints describe none of the restored records.
    for face_hash in PROFILE_PREVIEW_FACE_HASH
        .iter()
        .take(TITLE_PROFILE_SLOT_COUNT)
    {
        face_hash.store(0, Ordering::SeqCst);
    }
    if writable
        && game_module_base().is_ok()
        && let Some(address) =
            crate::gated_game_fn(PROFILE_RENDERER_REFRESH_RVA, "PROFILE_RENDERER_REFRESH_RVA")
    {
        let refresh: unsafe extern "system" fn() = unsafe { std::mem::transmute(address) };
        unsafe { refresh() };
    }
    SAVE_PICKER_ROW_RECORDS_RESTORED.fetch_add(1, Ordering::SeqCst);
    if !writable {
        SAVE_PICKER_ROW_RECORDS_RESTORE_UNWRITABLE.fetch_add(1, Ordering::SeqCst);
    }
    SAVE_PICKER_STAGED_ROW_COUNT.store(0, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "save-picker: restored the game's live ProfileSummary records over the staged browse rows for {reason} summary=0x{target:x} live=0x{live:x} bytes={snapshot_len} written={writable}"
    ));
    true
}

pub(crate) unsafe fn system_quit_save_swap_restore_profile_summary(reason: &str) {
    // Two independent restores: the picker's browse rows unconditionally, then the foreign preview's
    // backout unless committed. A successful preview takes the summary over from the staging, and
    // both snapshots hold the same game records, so the order is safe.
    unsafe { save_picker_restore_staged_row_records(reason) };
    let mut st = system_quit_save_swap_lock();
    if !st.preview_applied || st.committed {
        return;
    }
    if st.summary_ptr >= 0x10000 && !st.summary_snapshot.is_empty() {
        unsafe {
            core::ptr::copy_nonoverlapping(
                st.summary_snapshot.as_ptr(),
                st.summary_ptr as *mut u8,
                st.summary_snapshot.len(),
            );
        }
        if let Ok(_base) = game_module_base() {
            let refresh: unsafe extern "system" fn() = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(
                        PROFILE_RENDERER_REFRESH_RVA,
                        "PROFILE_RENDERER_REFRESH_RVA",
                    ) {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            unsafe { refresh() };
        }
        append_autoload_debug(format_args!(
            "system-quit-save-swap: restored live ProfileSummary snapshot for {reason} summary=0x{:x} bytes={}",
            st.summary_ptr,
            st.summary_snapshot.len()
        ));
    }
    // Everything describing the previewed save goes: the caches (dropped, since the active save's
    // bytes are not in hand; the next row populate reads them), a pending cursor move, the face
    // fingerprints and the unsourced-place-name mask.
    crate::startup_hooks::loading_cover::invalidate_profile_slot_caches(reason);
    SYSTEM_QUIT_PROFILE_SELECT_CURSOR_TARGET_SLOT.store(
        SYSTEM_QUIT_PROFILE_SELECT_CURSOR_TARGET_NONE,
        Ordering::SeqCst,
    );
    for face_hash in PROFILE_PREVIEW_FACE_HASH
        .iter()
        .take(TITLE_PROFILE_SLOT_COUNT)
    {
        face_hash.store(0, Ordering::SeqCst);
    }
    PROFILE_PREVIEW_PLACE_NAME_UNSOURCED.store(0, Ordering::SeqCst);
    let _ = system_quit_save_swap_restore_original_file(&st, reason);
    *st = SystemQuitSaveSwapState::default();
}

pub(crate) unsafe fn system_quit_save_swap_poll_preview(base: usize) {
    let tick = SYSTEM_QUIT_SAVE_SWAP_POLL_TICK.fetch_add(1, Ordering::SeqCst);
    if !tick.is_multiple_of(SYSTEM_QUIT_SAVE_SWAP_POLL_INTERVAL_TICKS) {
        return;
    }
    let (path, original_hash, original_len, original_modified_ns, preview_applied) = {
        let st = system_quit_save_swap_lock();
        if !st.armed || st.committed || st.path.is_empty() {
            return;
        }
        (
            st.path.clone(),
            st.original_hash,
            st.original_len,
            st.original_modified_ns,
            st.preview_applied,
        )
    };
    if preview_applied {
        return;
    }
    let Some((len, modified_ns)) = system_quit_file_stamp(&path) else {
        return;
    };
    if len == original_len && modified_ns == original_modified_ns {
        return;
    }
    let Ok(mut bytes) = fs::read(&path) else {
        return;
    };
    let raw_hash = system_quit_hash_bytes(&bytes);
    if raw_hash == original_hash {
        return;
    }
    // A partial copy must not be captured as a foreign preview.
    if er_save_loader::bnd4::parse_entries(&bytes).is_err() {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: replacement candidate changed but is not a valid BND4 yet path='{path}' len={len} hash=0x{raw_hash:016x}; waiting"
        ));
        return;
    }
    normalize_save_bytes_to_active_steam_id(base, &mut bytes, "system-quit-polled-candidate");
    let hash = system_quit_hash_bytes(&bytes);
    {
        let st = system_quit_save_swap_lock();
        if !system_quit_save_swap_restore_original_file(&st, "candidate-captured") {
            return;
        }
    }
    let mask = unsafe { system_quit_apply_foreign_profile_summary_preview(base, &bytes) };
    if mask == 0 {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: valid replacement candidate had no readable character slots path='{path}' len={len} hash=0x{hash:016x}; active file restored, preview not applied"
        ));
        return;
    }
    let mut st = system_quit_save_swap_lock();
    st.candidate_bytes = bytes;
    st.candidate_hash = hash;
    st.candidate_slot_mask = mask;
    st.preview_applied = true;
    append_autoload_debug(format_args!(
        "system-quit-save-swap: applied FOREIGN ProfileSummary preview from replacement path='{path}' len={len} hash=0x{hash:016x} slot_mask=0x{mask:x}; active save file restored until the user selects a foreign slot"
    ));
}

/// Park the live `05_010_ProfileSelect` cursor on the slot a foreign preview asked for, through the
/// game's own `CS::ProfileLoadDialog::SelectSaveSlot`.
///
/// A no-op unless a preview armed a target. It is retried from the per-frame ProfileSelect run and
/// cleared the moment the native call reports it found a row, so it moves the cursor exactly once
/// per preview and never fights a user who then navigates.
pub(crate) unsafe fn system_quit_park_profile_select_cursor(base: usize, dialog: usize) {
    let target = SYSTEM_QUIT_PROFILE_SELECT_CURSOR_TARGET_SLOT.load(Ordering::SeqCst);
    if target == SYSTEM_QUIT_PROFILE_SELECT_CURSOR_TARGET_NONE {
        return;
    }
    // While the file browser owns this 05_010 window its rows are directory entries.
    if SAVE_PICKER_MODE_ACTIVE.load(Ordering::SeqCst) != 0 {
        return;
    }
    if !unsafe { er_title_flow::profile_dialog_select_save_slot(base, dialog, target) } {
        // Rows not built yet, or no row for that slot: retried next frame, cleared by a restore.
        return;
    }
    SYSTEM_QUIT_PROFILE_SELECT_CURSOR_TARGET_SLOT.store(
        SYSTEM_QUIT_PROFILE_SELECT_CURSOR_TARGET_NONE,
        Ordering::SeqCst,
    );
    let cursor = unsafe { safe_read_i32(dialog + DIALOG_SLOT_CURSOR_B0C_OFFSET) }.unwrap_or(-1);
    let bound = unsafe { safe_read_i32(dialog + DIALOG_SLOT_BOUND_B08_OFFSET) }.unwrap_or(-1);
    append_autoload_debug(format_args!(
        "system-quit-save-swap: parked ProfileSelect cursor on the previewed save's slot {target} via native SelectSaveSlot dialog=0x{dialog:x} cursor={cursor} bound={bound}"
    ));
}

pub(crate) unsafe fn system_quit_save_swap_prepare_selected_slot(slot: i32) -> Result<bool, ()> {
    if !(0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&slot) {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: prepare selected slot skipped -- out-of-range slot={slot}"
        ));
        return Ok(false);
    }
    let mut st = system_quit_save_swap_lock();
    if !st.preview_applied || st.committed {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: prepare selected slot skipped slot={slot} preview_applied={} committed={} armed={} path_set={} candidate_len={} mask=0x{:x}",
            st.preview_applied,
            st.committed,
            st.armed,
            !st.path.is_empty(),
            st.candidate_bytes.len(),
            st.candidate_slot_mask
        ));
        return Ok(false);
    }
    let bit = 1usize << slot as usize;
    if st.candidate_slot_mask & bit == 0 {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: refusing ProfileSelect activation for slot {slot}; foreign preview active but slot bit is absent mask=0x{:x}",
            st.candidate_slot_mask
        ));
        return Err(());
    }
    if st.path.is_empty() || st.candidate_bytes.is_empty() {
        append_autoload_debug(format_args!(
            "system-quit-save-swap: refusing ProfileSelect activation for slot {slot}; foreign preview state incomplete path_set={} candidate_len={} mask=0x{:x}",
            !st.path.is_empty(),
            st.candidate_bytes.len(),
            st.candidate_slot_mask
        ));
        return Err(());
    }
    match write_save_bytes_for_overwrite(&st.path, &st.candidate_bytes) {
        Ok(()) => {
            st.committed = true;
            st.recommitted = false;
            st.armed = false;
            append_autoload_debug(format_args!(
                "system-quit-save-swap: committed foreign save before slot activation path='{}' slot={slot} len={} hash=0x{:016x}; fresh deserialize will read this file",
                st.path,
                st.candidate_bytes.len(),
                st.candidate_hash
            ));
            Ok(true)
        }
        Err(err) => {
            append_autoload_debug(format_args!(
                "system-quit-save-swap: FAILED to commit foreign save for slot {slot} path='{}': {err}; blocking activation to avoid loading stale/original bytes",
                st.path
            ));
            Err(())
        }
    }
}

pub(crate) fn make_save_file_writable_for_overwrite(path: &str) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            // Windows-only DLL: this clears FILE_ATTRIBUTE_READONLY; the lint is about the Unix
            // behavior (0o666 for everyone).
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

pub(crate) fn write_save_bytes_for_overwrite(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    make_save_file_writable_for_overwrite(path);
    fs::write(path, bytes)
}

/// Re-commit the foreign candidate bytes after the game's return-title save completes (bc4 terminal).
/// That save re-writes the active slot (+ profile summary) into the active file ~400ms after the
/// activation-time commit (gm-snap: bc4 1 -> save_state=1 -> bc4 terminal), so a pick sharing the
/// active character's slot index reloaded the resident character (run
/// seamless-save-smoke-20260706-144801). By bc4 terminal that write is done and the fresh
/// deserialize is seconds away, so a second write wins; the old character was already saved before
/// ProfileSelect opened. Idempotent per switch via `recommitted` (the terminal block re-enters when
/// the final functor submit defers).
pub(crate) fn system_quit_save_swap_recommit_after_return_title_save() {
    let candidate = {
        let mut st = system_quit_save_swap_lock();
        if !st.committed || st.recommitted || st.path.is_empty() || st.candidate_bytes.is_empty() {
            return;
        }
        match write_save_bytes_for_overwrite(&st.path, &st.candidate_bytes) {
            Ok(()) => {
                st.recommitted = true;
                append_autoload_debug(format_args!(
                    "system-quit-save-swap: RE-committed foreign save after return-title save (bc4 terminal) path='{}' len={} hash=0x{:016x}; the game's return-title save had re-written the ACTIVE slot over the activation-time commit",
                    st.path,
                    st.candidate_bytes.len(),
                    st.candidate_hash
                ));
            }
            Err(err) => {
                append_autoload_debug(format_args!(
                    "system-quit-save-swap: FAILED to re-commit foreign save after return-title save path='{}': {err}; a same-slot switch will fresh-deserialize the clobbered ACTIVE slot",
                    st.path
                ));
                return;
            }
        }
        // Cloned rather than `mem::take`n; see the callee's doc for why emptying it would race.
        st.candidate_bytes.clone()
    };
    let Ok(base) = game_module_base() else {
        return;
    };
    let summary = unsafe { system_quit_profile_summary_ptr() };
    unsafe { reapply_profile_summary_after_return_title_save(base, summary, &candidate) };
}

/// The game-owned save file a Load-Save-Profiles pick has committed foreign character bytes into this
/// switch, or `None` when no runtime foreign pick is active (normal boot / config-only autoload).
///
/// `system_quit_save_swap_prepare_selected_slot` overwrites the active `%APPDATA%/EldenRing/<steamid>/
/// ER0000.{sl2,co2}` file (`st.path`: the game-owned default, never the read-only picked source or
/// the configured `save_file`) with the candidate bytes and sets `committed`. The own-load feed
/// (`own_load_read_sl2_bytes`) reads this file instead of `save_file` for that one load.
pub(crate) fn system_quit_committed_foreign_save_path() -> Option<String> {
    let st = system_quit_save_swap_lock();
    if st.committed && !st.path.is_empty() && !st.candidate_bytes.is_empty() {
        Some(st.path.clone())
    } else {
        None
    }
}
