//! The product's half of the System>Quit **Load Build from URL** row (the row is
//! `er_quit_menu_core::build_url_row`, its link field `er_quit_menu_core::build_url_editor`): the
//! tick wrapper that polls the portrait verify window, and the character-panel portrait refresh an
//! applied import reaches through the `QuitMenuHost` seam's `build_import_applied`.

use super::*;

/// One frame of the build importer, driven from the product's recurring `FrameBegin` task.
///
/// # Safety
///
/// Game task thread only -- the context every mutation inside the runtime requires.
pub(crate) unsafe fn system_quit_build_import_tick() {
    // Polled before the row tick's early return: the verify window outlives the import's frame.
    // Safety: the caller's game-task contract.
    unsafe { er_profile_summary_core::portrait_verify_tick() };
    // Safety: same game-task contract.
    unsafe { er_quit_menu_core::build_url_row::system_quit_build_import_tick() };
}

// ---- the character panel's portrait --------------------------------------------------------
//
// The rationale lives in `er_profile_summary_core::portrait_refresh`; only the
// `kick_target_profile_slot` step stays here, beside the loading-cover pipeline that also drives it.

/// Re-derive the live character's own record and ask both character portraits to rebuild from it.
///
/// Two surfaces with two producers:
///
/// * the `CSMenuAsmModelRend` whose offscreen target is `SYSTEX_Menu_Profile{NN}` in
///   `05_010_ProfileSelect`, dressed from a record only, so the record is re-derived first;
/// * the `CSMenuFaceModelRend` at `OptionSettingTopDialog+0x1890` (`SYSTEX_Menu_StatusFace`, the
///   Quit panel portrait), rebuilt from live `PlayerGameData` by its builder on the menu pump; this
///   only arms it (`er_profile_summary_core::quit_panel_portrait`).
///
/// # Safety
///
/// Game task thread, character in the world, called once per applied import.
pub(crate) unsafe fn build_url_refresh_character_portrait() {
    // Armed first and unconditionally: the Quit panel's portrait reads no record, so an
    // unattributable slot below does not stop it.
    er_profile_summary_core::arm_quit_panel_portrait_refresh();
    let Some(slot) = portrait_loaded_slot_confirmed() else {
        er_profile_summary_core::note_unattributable_slot();
        return;
    };
    // Step one, the record. Safety: game task thread and a live character, which is what the
    // native's own save-lane callers hold.
    if !matches!(
        unsafe { er_profile_summary_core::sync_record_for_import(slot) },
        er_profile_summary_core::LiveSync::Synced { .. }
    ) {
        return;
    }
    // Step two, the model. Safety: same context; the target is vtable-checked before it is used.
    let Some(target) = (unsafe { er_profile_summary_core::portrait_rebuild_target(slot) }) else {
        return;
    };
    // The kick's per-slot latch paces a per-frame cadence; an import is an edge that owes a rebuild.
    PORTRAIT_KICK_SLOT_KEY.store(0, Ordering::SeqCst);
    PORTRAIT_KICK_RENDERER.store(0, Ordering::SeqCst);
    // Safety: live summary and a renderer whose vtable was just checked against the profile
    // renderer's, on the game task thread.
    let fired =
        unsafe { kick_target_profile_slot(target.base, target.summary, target.renderer, slot) };
    er_profile_summary_core::note_portrait_rebuild(slot, target.renderer, fired);
}
