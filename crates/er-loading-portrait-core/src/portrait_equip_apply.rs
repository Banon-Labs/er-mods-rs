//! Put the character's own equipment back into the ChrAsm the native feed just stripped.
//!
//! The unsafe half of [`crate::portrait_equip_restore`] (which has the why and the disassembly):
//! read both live `equipment_param_ids` arrays, write the record's values into the renderer inbox,
//! publish the semaphores.
//!
//! It must run after `set_model_source` and before the `+0x754` build kick: the loading-cover
//! per-slot kick is the one place both hold. A failure bumps `PORTRAIT_EQUIP_RESTORE_FAILURES`, so
//! it never looks like a repair with nothing to do.

use core::sync::atomic::Ordering;

use crate::prelude::*;

/// Kicks whose restore is logged; the counters carry every kick.
const RESTORE_LOG_KICK_LIMIT: usize = 4;

/// Count and name a failed restore.
fn restore_failed(slot: i32) {
    PORTRAIT_EQUIP_RESTORE_FAILURES.fetch_add(1, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "loading-portrait: equipment restore FAILED for slot {slot} -- the portrait is being built from the feed's stripped ChrAsm (no weapon, bare hands and legs)"
    ));
}

/// Byte offset of `equipment_param_ids[index]` within a `ChrAsm`.
fn chr_asm_param_id_offset(index: usize) -> usize {
    CHR_ASM_EQUIPMENT_PARAM_IDS_OFFSET + index * core::mem::size_of::<i32>()
}

/// Read a whole 22-entry `equipment_param_ids` array out of a live `ChrAsm`.
///
/// # Safety
///
/// `chr_asm` must be a live `CS::ChrAsm`. Every read is fault-guarded, so a stale pointer yields
/// `None` rather than a fault -- but a pointer to a different object would be read as one.
unsafe fn read_param_ids(chr_asm: usize) -> Option<[i32; PORTRAIT_EQUIP_ENTRY_COUNT]> {
    let mut ids = [PORTRAIT_EQUIP_EMPTY_ID; PORTRAIT_EQUIP_ENTRY_COUNT];
    for (index, id) in ids.iter_mut().enumerate() {
        *id = unsafe { safe_read_i32(chr_asm + chr_asm_param_id_offset(index)) }?;
    }
    Some(ids)
}

/// Restore the record's `equipment_param_ids` over the ones `set_model_source` left in the renderer
/// inbox, and report what that changed.
///
/// `None` (counted) when either array could not be read whole; the caller carries on either way.
///
/// # Safety
///
/// `renderer` must be a live `CSMenuProfModelRend` whose `set_model_source` has already run, and
/// `record_chr_asm` the `ChrAsm` inside the matching `ProfileSummary` record. Must be called on the
/// game thread, between the feed and the build kick -- the renderer's own steps read this memory.
pub unsafe fn portrait_equip_restore_apply(
    renderer: usize,
    record_chr_asm: usize,
    slot: i32,
) -> Option<PortraitEquipRestore> {
    let inbox = renderer + PROFILE_RENDERER_CHR_ASM_INBOX_OFFSET;
    let Some(record_ids) = (unsafe { read_param_ids(record_chr_asm) }) else {
        restore_failed(slot);
        return None;
    };
    let Some(fed_ids) = (unsafe { read_param_ids(inbox) }) else {
        restore_failed(slot);
        return None;
    };
    let Some(report) = portrait_equip_restore_report(&record_ids, &fed_ids) else {
        restore_failed(slot);
        return None;
    };
    for (index, wanted) in record_ids.iter().enumerate() {
        if fed_ids[index] == *wanted {
            continue;
        }
        let address = inbox + chr_asm_param_id_offset(index);
        // SAFETY: `address` is inside the renderer's own inbox `ChrAsm`, whose extent is fixed by
        // `CHR_ASM_SIZE`, `index` is bounded by the array the read filled, and that read just proved
        // the dword mapped on this thread.
        unsafe { core::ptr::write_volatile(address as *mut i32, *wanted) };
    }
    // The record's grip, for the idle-anim choice (the renderer's live stage does not carry it).
    if let Some(arm_style) = unsafe { safe_read_i32(record_chr_asm + CHR_ASM_EQUIPMENT_OFFSET) } {
        // Stored per kick, not latched: it is an input to the next build, and each kick may be a
        // different character.
        PORTRAIT_EQUIP_RECORD_ARM_STYLE.store(portrait_equip_pack(arm_style), Ordering::SeqCst);
    }
    unsafe { restore_equipment_block(inbox, record_chr_asm) };
    PORTRAIT_EQUIP_RESTORE_KICKS.fetch_add(1, Ordering::SeqCst);
    if portrait_equip_restore_is_material(&report) {
        PORTRAIT_EQUIP_RESTORE_WEAPON_SLOTS
            .fetch_add(report.weapon_slots_restored, Ordering::SeqCst);
        PORTRAIT_EQUIP_RESTORE_AMMO_SLOTS.fetch_add(report.ammo_slots_restored, Ordering::SeqCst);
        PORTRAIT_EQUIP_RESTORE_PROTECTOR_SLOTS
            .fetch_add(report.protector_slots_restored, Ordering::SeqCst);
    } else {
        PORTRAIT_EQUIP_RESTORE_NOOP_KICKS.fetch_add(1, Ordering::SeqCst);
    }
    // Per index, not an iterator: `scripts/check-oracle-writers.py` recognizes a writer only by
    // `&NAME[..]` or `NAME[..].store(`.
    portrait_equip_latch_first(&PORTRAIT_EQUIP_RESTORE_RECORD_ID[0], report.right_weapon_id);
    portrait_equip_latch_first(&PORTRAIT_EQUIP_RESTORE_RECORD_ID[1], report.left_weapon_id);
    portrait_equip_latch_first(&PORTRAIT_EQUIP_RESTORE_RECORD_ID[2], report.hands_id);
    portrait_equip_latch_first(&PORTRAIT_EQUIP_RESTORE_RECORD_ID[3], report.legs_id);
    // Logged here, not at the call site: `scripts/check-crate-extraction-roadmap.py` ratchets
    // er-quickload's `experiments/**` down.
    if PORTRAIT_EQUIP_RESTORE_KICKS.load(Ordering::SeqCst) <= RESTORE_LOG_KICK_LIMIT {
        append_autoload_debug(format_args!(
            "loading-portrait: equipment restored over the native feed for slot {slot}: weapons={} ammo={} protectors={} (record right={} left={} hands={} legs={})",
            report.weapon_slots_restored,
            report.ammo_slots_restored,
            report.protector_slots_restored,
            report.right_weapon_id,
            report.left_weapon_id,
            report.hands_id,
            report.legs_id,
        ));
    }
    Some(report)
}

/// Put the record's whole `ChrAsmEquipment` block back over the one the feed left in the inbox.
///
/// The param ids restore weapons but not the grip: `armStyle` is in this block (`ChrAsm+0x08`),
/// and `FUN_1409e86f0` reads it (`getSelectedWeaponSlotIndex(&equipment.armStyle, 0|1)`) for
/// handedness and each hand's active slot. Writing `CSChrAsmModelIns+0x328` afterwards stuck but
/// changed nothing on screen (run br-20260907-191016-4020): the value is consumed when the parts
/// attach, so it is written here, before the `+0x754` kick. The whole 28-byte block, because the
/// selected-slot indices follow `armStyle`.
///
/// # Safety
///
/// Both pointers must be live `ChrAsm`-shaped memory on the game thread; every dword is proved
/// readable at its destination before it is written, so a stale pointer writes nothing.
unsafe fn restore_equipment_block(inbox: usize, record_chr_asm: usize) {
    let fed_arm_style = unsafe { safe_read_i32(inbox + CHR_ASM_EQUIPMENT_OFFSET) };
    if let Some(fed) = fed_arm_style {
        PORTRAIT_EQUIP_INBOX_ARM_STYLE_FED.store(portrait_equip_pack(fed), Ordering::SeqCst);
    }
    let mut wrote = false;
    for offset in (0..CHR_ASM_EQUIPMENT_SIZE).step_by(core::mem::size_of::<i32>()) {
        let at = CHR_ASM_EQUIPMENT_OFFSET + offset;
        let (Some(wanted), Some(have)) = (unsafe { safe_read_i32(record_chr_asm + at) }, unsafe {
            safe_read_i32(inbox + at)
        }) else {
            continue;
        };
        if wanted == have {
            continue;
        }
        // SAFETY: the read above proved this dword mapped and readable on this thread, and `at` is
        // bounded by the equipment block's own size.
        unsafe { core::ptr::write_volatile((inbox + at) as *mut i32, wanted) };
        wrote = true;
    }
    if !wrote {
        return;
    }
    PORTRAIT_EQUIP_INBOX_ARM_STYLE_WRITES.fetch_add(1, Ordering::SeqCst);
    if let Some(back) = unsafe { safe_read_i32(inbox + CHR_ASM_EQUIPMENT_OFFSET) } {
        PORTRAIT_EQUIP_INBOX_ARM_STYLE_READBACK.store(portrait_equip_pack(back), Ordering::SeqCst);
    }
}
