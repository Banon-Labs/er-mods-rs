use std::{fs, sync::atomic::Ordering};

use eldenring::cs::PlayerIns;

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, ffi::*, hooks::*, telemetry::*};

use super::*;

pub(crate) use er_telemetry_core::counters::PRODUCT_CONTINUE_EMPTY_PROFILE_ESCALATED;
pub(crate) use er_telemetry_core::counters::PRODUCT_CONTINUE_EMPTY_PROFILE_TICKS;
use er_telemetry_core::counters::{
    PRODUCT_CONTINUE_NO_PLAYER_PICKER_OFFERED, PRODUCT_CONTINUE_NO_PLAYER_TICKS,
};

/// Does the container the game will read hold a character in the configured slot? The parse is
/// `er_save_loader::bnd4::container_holds_character` (the `USER_DATA010.active_slot` bitmap).
/// Cached, `None` included: the caller runs per frame, the container is ~29 MB, and the answer
/// cannot change during a boot.
fn configured_slot_holds_a_character(slot: i32) -> Option<bool> {
    static ANSWER: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *ANSWER.get_or_init(|| {
        let slot = usize::try_from(slot).ok()?;
        let path = crate::configured_or_default_save_file()?;
        let held = er_save_loader::bnd4::container_holds_character(&path, slot)?;
        append_autoload_debug(format_args!(
            "product-core-autoload: container truth for the configured slot -- slot={slot} holds_a_character={held} container='{}'",
            path.display()
        ));
        Some(held)
    })
}

/// The configured slot's fingerprint, after repairing a `CS::ProfileSummary` the game's boot read
/// left empty. The game deserializes it once per boot; run 2026-09-05 20:58:51 got "completed,
/// result code 0" instead of `3`, skipped `GetProfileSummary`, and left all ten records zeroed. When
/// the container says the slot holds a character and the live record does not, rebuild the records
/// from the container (the picked path's writer). A genuinely vacant slot still escalates.
unsafe fn fingerprint_slot_repairing_an_empty_summary(slot: i32) -> (bool, i32, u32, usize) {
    let live = unsafe { profile_slot_fingerprint(slot) };
    if live.0 || configured_slot_holds_a_character(slot) != Some(true) {
        return live;
    }
    if !refresh_boot_default_profile_summary() {
        return live;
    }
    unsafe { profile_slot_fingerprint(slot) }
}

pub(crate) unsafe fn product_continue_action_ready(
    ready: &ProductCoreAutoloadReady,
    base: usize,
    gm: usize,
    slot: i32,
) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if slot < OWN_STEPPER_SLOT_ZERO
        || gm == null
        || OWN_STEPPER_MENU_OPENED.load(Ordering::SeqCst) == OWN_STEPPER_MENU_OPENED_NO
    {
        return false;
    }
    let dialog_vt = unsafe { safe_read_usize(ready.title_dialog) }.unwrap_or(null);
    // Both sides are 0 on failure, so 0 must not count as a match.
    let want_dialog_vt = er_game_base::mem::game_data_addr(
        base,
        TITLE_TOP_DIALOG_VTABLE_RVA,
        "TITLE_TOP_DIALOG_VTABLE_RVA",
    );
    want_dialog_vt != null && dialog_vt == want_dialog_vt
}
/// `CS::MenuItem`'s constant-false accept predicate: a 3-byte `xor eax,eax; ret` leaf a row carries
/// at `+0xf8` while it is not accept-ready.
///
/// 2.7.2.0 rva `0x7af0a0` (`33 c0 c3`), a `.pdata`-less leaf nothing calls: its address is taken
/// only by the rip-relative `lea` (`48 8d 05 44 0d 00 00`) at +0xa5 in the idle ctor `0x1407ae2b0`.
/// Too short to hook; only compared.
const MENU_ITEM_ACCEPT_IDLE_RVA: usize = 0x007af0a0;

/// `CS::MenuItem`'s real accept predicate: the row is selectable. 2.7.2.0 rva.
pub(crate) const MENU_ITEM_ACCEPT_NATIVE_RVA: usize = 0x007aeb40;

/// Is `accept_predicate` the constant-false idle predicate? Resolved, and never satisfied by zero:
/// a refusal resolves to 0 and an uninitialised row reads 0 at `+0xf8`.
fn accept_predicate_is_idle(base: usize, accept_predicate: usize) -> bool {
    let idle = er_game_base::mem::game_data_addr(
        base,
        MENU_ITEM_ACCEPT_IDLE_RVA,
        "MENU_ITEM_ACCEPT_IDLE_RVA",
    );
    idle != 0 && accept_predicate == idle
}

pub(crate) fn record_continue_candidate(item: usize, accept_predicate: usize, base: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if item == null {
        return;
    }
    MENU_CONTINUE_CANDIDATE_HITS.fetch_add(1, Ordering::SeqCst);
    MENU_CONTINUE_CANDIDATE_ITEM.store(item, Ordering::SeqCst);
    let prior = MENU_CONTINUE_CANDIDATE_LAST_ACCEPT.swap(accept_predicate, Ordering::SeqCst);
    if prior != null && prior != accept_predicate {
        MENU_CONTINUE_CANDIDATE_ACCEPT_CHANGES.fetch_add(1, Ordering::SeqCst);
        append_continue_trace(format_args!(
            "MENU-CONTINUE-CANDIDATE accept predicate changed item=0x{item:x} prior=0x{prior:x} now=0x{accept_predicate:x}"
        ));
    }
    let native_accept = er_game_base::mem::game_data_addr(
        base,
        MENU_ITEM_ACCEPT_NATIVE_RVA,
        "MENU_ITEM_ACCEPT_NATIVE_RVA",
    );
    if base != null && native_accept != null && accept_predicate == native_accept {
        MENU_CONTINUE_CANDIDATE_NATIVE_ACCEPT_HITS.fetch_add(1, Ordering::SeqCst);
    } else if base != null && accept_predicate_is_idle(base, accept_predicate) {
        MENU_CONTINUE_CANDIDATE_IDLE_ACCEPT_HITS.fetch_add(1, Ordering::SeqCst);
    } else {
        MENU_CONTINUE_CANDIDATE_OTHER_ACCEPT_HITS.fetch_add(1, Ordering::SeqCst);
    }
}
pub(crate) unsafe fn product_continue_item_action(base: usize) -> Option<NativeContinueItemAction> {
    const DOCALL_VTABLE_SLOT_10: usize = 0x10;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let item = MENU_CONTINUE_ITEM.load(Ordering::SeqCst);
    if item == null {
        let candidate = MENU_CONTINUE_CANDIDATE_ITEM.load(Ordering::SeqCst);
        if candidate != null {
            append_autoload_debug(format_args!(
                "product-core-autoload: ignoring diagnostic Continue candidate=0x{candidate:x}; waiting for semantic native-accept MENU_CONTINUE_ITEM instead"
            ));
        }
        return None;
    }
    let item_vt = unsafe { safe_read_usize(item) }?;
    if item_vt
        != er_game_base::mem::game_data_addr(
            base,
            MENU_WINDOW_JOB_VTABLE_RVA,
            "MENU_WINDOW_JOB_VTABLE_RVA",
        )
    {
        append_autoload_debug(format_args!(
            "product-core-autoload: native Continue MenuWindowJob rejected item=0x{item:x} vt=0x{item_vt:x} expected=0x{:x}",
            er_game_base::mem::game_data_addr(
                base,
                MENU_WINDOW_JOB_VTABLE_RVA,
                "MENU_WINDOW_JOB_VTABLE_RVA"
            )
        ));
        return None;
    }
    let functor = unsafe { safe_read_usize(item + MENU_ITEM_FUNCTOR_A8_OFFSET) }?;
    if functor == null {
        return None;
    }
    let functor_vt = unsafe { safe_read_usize(functor) }?;
    let do_call = unsafe { safe_read_usize(functor_vt + DOCALL_VTABLE_SLOT_10) }?;
    // Resolved, and never satisfied by zero (`game_data_addr` answers 0 off 2.7.2.0).
    let expected_do_call = er_game_base::mem::game_data_addr(
        base,
        MENU_TITLE_CONTINUE_DOCALL_RVA,
        "MENU_TITLE_CONTINUE_DOCALL_RVA",
    );
    if expected_do_call == 0 || do_call != expected_do_call {
        append_autoload_debug(format_args!(
            "product-core-autoload: native Continue MenuWindowJob rejected item=0x{item:x} functor=0x{functor:x} docall=0x{do_call:x} expected=0x{expected_do_call:x}"
        ));
        return None;
    }
    const MENU_ITEM_ACCEPT_PREDICATE_F8_OFFSET: usize = 0xf8;
    let accept_predicate = unsafe { safe_read_usize(item + MENU_ITEM_ACCEPT_PREDICATE_F8_OFFSET) }?;
    record_continue_candidate(item, accept_predicate, base);
    // The native-accept check below also rejects these; this one only gives the precise log line.
    if accept_predicate_is_idle(base, accept_predicate) {
        append_autoload_debug(format_args!(
            "product-core-autoload: native Continue MenuWindowJob rejected item=0x{item:x} accept_predicate=0x{accept_predicate:x} (constant false idle predicate) -- not a semantic accept-ready Continue item"
        ));
        return None;
    }
    if accept_predicate
        != er_game_base::mem::game_data_addr(
            base,
            MENU_ITEM_ACCEPT_NATIVE_RVA,
            "MENU_ITEM_ACCEPT_NATIVE_RVA",
        )
    {
        append_autoload_debug(format_args!(
            "product-core-autoload: native Continue MenuWindowJob rejected item=0x{item:x} accept_predicate=0x{accept_predicate:x} expected native accept predicate 0x{:x}",
            er_game_base::mem::game_data_addr(
                base,
                MENU_ITEM_ACCEPT_NATIVE_RVA,
                "MENU_ITEM_ACCEPT_NATIVE_RVA"
            )
        ));
        return None;
    }
    if MENU_CONTINUE_ITEM
        .compare_exchange(
            TITLE_OWNER_SCAN_START_ADDRESS,
            item,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_ok()
    {
        append_autoload_debug(format_args!(
            "product-core-autoload: promoted candidate native Continue MenuWindowJob item=0x{item:x} accept_predicate=0x{accept_predicate:x}"
        ));
    }
    let result = unsafe { safe_read_usize(item + MENU_ITEM_DIALOG_RESULT_130_OFFSET) }?;
    if result == null {
        return None;
    }
    let result_vt = unsafe { safe_read_usize(result) }?;
    if !vtable_in_game_image(result_vt, base) {
        append_autoload_debug(format_args!(
            "product-core-autoload: native Continue MenuWindowJob rejected item=0x{item:x} result=0x{result:x} result_vt=0x{result_vt:x}"
        ));
        return None;
    }
    Some(NativeContinueItemAction {
        item,
        result,
        result_vt,
        functor,
        do_call,
    })
}
pub(crate) unsafe fn submit_native_continue_item_action(
    action: NativeContinueItemAction,
    base: usize,
) -> Option<i32> {
    const MENU_ITEM_RESULT_MODE_UNKNOWN: i32 = i32::MIN;
    let diagnostic_mode = unsafe { safe_read_i32(action.result + MENU_ITEM_RESULT_MODE_58_OFFSET) }
        .unwrap_or(MENU_ITEM_RESULT_MODE_UNKNOWN);
    let event_handler =
        unsafe { safe_read_usize(action.result_vt + MENU_ITEM_RESULT_EVENT_SLOT_60_OFFSET) }?;
    if !vtable_in_game_image(event_handler, base) {
        append_autoload_debug(format_args!(
            "product-core-autoload: native Continue submit ABI rejected item=0x{:x} result=0x{:x} result_vt=0x{:x} event_handler=0x{event_handler:x} diagnostic_mode={diagnostic_mode}",
            action.item, action.result, action.result_vt
        ));
        return None;
    }
    #[allow(dead_code)] // Retained: Decoded FD4 event-payload shape for the Continue wrapper; the current submit path logs the ABI instead of building the event.
    const CONTINUE_WRAPPER_EVENT_WORDS: usize = 2;
    #[allow(dead_code)] // Retained: Word index within the decoded Continue event payload; see CONTINUE_WRAPPER_EVENT_WORDS.
    const CONTINUE_WRAPPER_EVENT_CODE_INDEX: usize = 0;
    #[allow(dead_code)] // Retained: Word index within the decoded Continue event payload; see CONTINUE_WRAPPER_EVENT_WORDS.
    const CONTINUE_WRAPPER_EVENT_PAYLOAD_INDEX: usize = 1;
    let native_submit = er_game_base::mem::game_data_addr(
        base,
        MENU_WINDOW_CLOSE_WITH_FAILED_RVA,
        "MENU_WINDOW_CLOSE_WITH_FAILED_RVA",
    );
    // Logged, not called -- resolved anyway, so the log names the running build's address.
    let fd4_event_constructor = er_game_base::mem::game_data_addr(
        base,
        FD4_EVENT_CONSTRUCTOR_RVA,
        "FD4_EVENT_CONSTRUCTOR_RVA",
    );
    let native_submit_fn: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute(native_submit) };
    append_autoload_debug(format_args!(
        "product-core-autoload: native Continue submit ABI proven item=0x{:x} result=0x{:x} result_vt=0x{:x} event_handler=0x{event_handler:x} native_submit=0x{native_submit:x} fd4_event_ctor=0x{fd4_event_constructor:x} diagnostic_mode={diagnostic_mode} -- result+0x58 logged only, never used as readiness",
        action.item, action.result, action.result_vt
    ));
    unsafe { native_submit_fn(action.result) };
    append_autoload_debug(format_args!(
        "product-core-autoload: native Continue submit dispatcher returned after event_handler=0x{event_handler:x} -- modal-confirm wait remains disabled downstream until loaded evidence"
    ));
    Some(diagnostic_mode)
}
/// What is wrong with the save this boot gave up on, in a sentence the player can act on, read from
/// the container: unreadable or empty (pick another file), no character in the requested slot (name
/// the slots that exist), or a real character there (the save is fine; this mod failed). The 28 MB
/// read on the game task is acceptable only because the boot is already dead.
fn picker_detail_for_configured_save(slot: i32) -> ConfiguredSaveTruth {
    let Some(path) = crate::configured_or_default_save_file() else {
        return ConfiguredSaveTruth::nothing_to_load(
            "No save file is configured for this run.".to_owned(),
        );
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let Ok(bytes) = std::fs::read(&path) else {
        return ConfiguredSaveTruth::nothing_to_load(format!(
            "{name} could not be read from disk."
        ));
    };
    let slots = er_save_picker_core::slots::parse_save_character_slots(&bytes);
    if slots.is_empty() {
        return ConfiguredSaveTruth::nothing_to_load(format!("{name} holds no characters at all."));
    }
    match slots.iter().find(|info| info.slot as i32 == slot) {
        Some(found) => ConfiguredSaveTruth {
            loadable: Some((path, found.slot)),
            detail: format!(
                "{name} slot {slot} holds {} at level {}, so the save itself is fine -- this mod failed to start the load.",
                found.name, found.level
            ),
        },
        None => {
            let held: Vec<String> = slots
                .iter()
                .map(|info| format!("{} in slot {}", info.name, info.slot))
                .collect();
            ConfiguredSaveTruth::nothing_to_load(format!(
                "{name} has no character in slot {slot}. It holds {}.",
                held.join(", ")
            ))
        }
    }
}

/// What the configured save holds in the slot this run asked for.
struct ConfiguredSaveTruth {
    /// The configured container and the slot in it holding a character, which the mod can commit
    /// without asking.
    loadable: Option<(std::path::PathBuf, usize)>,
    /// Why the picker is being raised, in a sentence the player can act on.
    detail: String,
}

impl ConfiguredSaveTruth {
    fn nothing_to_load(detail: String) -> Self {
        Self {
            loadable: None,
            detail,
        }
    }
}

/// Offer the save picker when the boot is provably dead, not merely slow: the four facts
/// `read_boot_progress_facts` reads (local player, `InGameStep` request code, live `MenuJob`,
/// loading-screen mode) all say nothing is running or queued. The tick count is a three-frame
/// debounce, not a timeout; a timeout cannot tell slow from dead.
///
/// # Safety
///
/// Game task thread, the context `product_continue_autoload_tick` already requires.
unsafe fn product_continue_offer_picker_if_boot_is_dead(
    base: usize,
    owner: usize,
    slot: i32,
    tick: u64,
) {
    let offered = PRODUCT_CONTINUE_NO_PLAYER_PICKER_OFFERED.load(Ordering::SeqCst) != 0;
    // Safety: game task thread, and `owner` is the title step this tick was handed.
    let player_present = unsafe { PlayerIns::local_player_mut() }.is_ok();
    let facts =
        unsafe { er_title_flow::boot_hold::read_boot_progress_facts(base, owner, player_present) };
    let ticks = er_title_flow::boot_hold::dead_boot_next_ticks(
        PRODUCT_CONTINUE_NO_PLAYER_TICKS.load(Ordering::SeqCst) as u64,
        facts,
    );
    PRODUCT_CONTINUE_NO_PLAYER_TICKS.store(ticks as usize, Ordering::SeqCst);
    if er_title_flow::boot_hold::no_player_action(ticks, offered)
        != er_title_flow::boot_hold::NoPlayerAction::OfferPicker
    {
        return;
    }
    PRODUCT_CONTINUE_NO_PLAYER_PICKER_OFFERED.store(1, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "product-core-autoload: *** this boot is dead, not slow (slot={slot} tick={tick}) *** -- {facts:?} for {ticks} consecutive ticks: no player, no in-game step request, no menu job and no loading screen, so nothing is running and nothing is queued that could ever produce a character; arming the missing-save picker so the user can choose a save that loads"
    ));
    let truth = picker_detail_for_configured_save(slot);
    er_save_picker_core::reason::record_reason_detail(truth.detail.clone());
    let armed = crate::offer_missing_save_picker(
        er_save_picker_core::reason::MissingSaveReason::BootNeverStartedTheLoad,
    );
    append_autoload_debug(format_args!(
        "product-core-autoload: dead-boot picker arm requested for slot={slot} -> armed_by_this_call={armed}"
    ));
    // The arm makes the save-data job wait and re-read; when the configured slot holds a character,
    // commit it rather than ask. On 1.17.1 this commit is the loader (br-20260913-030551-d8d9);
    // a refusal leaves the picker up with its reason.
    let Some((path, picked_slot)) = truth.loadable else {
        return;
    };
    append_autoload_debug(format_args!(
        "product-core-autoload: the configured save holds a character in slot {picked_slot}, so committing it instead of asking -- '{}'",
        path.display()
    ));
    let committed = er_save_picker_core::overlay::commit_missing_save_selection(
        &path,
        picked_slot,
        "configured-save",
    );
    append_autoload_debug(format_args!(
        "product-core-autoload: configured-save commit for slot={picked_slot} -> committed={committed}{}",
        if committed {
            ""
        } else {
            "; the picker stays up with the refusal on screen"
        }
    ));
}

pub(crate) unsafe fn product_continue_autoload_tick(
    owner: usize,
    base: usize,
    gm: usize,
    slot: i32,
    tick: u64,
    ready: &ProductCoreAutoloadReady,
) {
    const PRODUCT_CONTINUE_C30_ZERO: i32 = 0;
    const PRODUCT_CONTINUE_B80_MODAL_WAIT: i32 = 1;
    const PRODUCT_CONTINUE_NEW_GAME_BLOCKED: u8 = 1;
    const PRODUCT_CONTINUE_WAIT_LOG_TICKS: u64 = 30;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let phase = FULLREAD_PHASE.load(Ordering::SeqCst);
    let read_i32 = |off: usize| unsafe { safe_read_i32(gm + off) }.unwrap_or(GAME_MAN_C30_UNSET);

    // Before any phase branch: a boot that never gets far enough to decide anything reaches none of
    // the other picker hand-backs (run br-20260913-023348-3b9d sat at the title for good). One-shot.
    unsafe { product_continue_offer_picker_if_boot_is_dead(base, owner, slot, tick) };

    if phase == FULLREAD_PHASE_DONE {
        return;
    }

    if phase == FULLREAD_PHASE_SUBMIT {
        // On a switch, wait until the old world is gone (no local player): firing now sets
        // `GameMan::saveState=2` and DoSaveStuff deserializes into the live world, crashing in
        // CSGaitemImp::Deserialize (1.16.2 0x67141a). Passes at once on boot.
        if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst) != SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE
            && unsafe { PlayerIns::local_player_mut() }.is_ok()
        {
            if tick % PRODUCT_CONTINUE_WAIT_LOG_TICKS == null as u64 {
                append_autoload_debug(format_args!(
                    "product-core-autoload: SWITCH deferring Continue-load until old world torn down -- local player still present slot={slot} tick={tick}"
                ));
            }
            return;
        }
        if !unsafe { product_continue_action_ready(ready, base, gm, slot) } {
            if tick % PRODUCT_CONTINUE_WAIT_LOG_TICKS == null as u64 {
                append_autoload_debug(format_args!(
                    "product-core-autoload: Continue submit gated off dialog=0x{:x} menu_latch={} slot={slot} -- semantic menu readiness not stable",
                    ready.title_dialog, ready.menu_opened_latch
                ));
            }
            return;
        }
        let save_state_before = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        if save_state_before != OWN_STEPPER_B80_IDLE {
            if tick % PRODUCT_CONTINUE_WAIT_LOG_TICKS == null as u64 {
                append_autoload_debug(format_args!(
                    "product-core-autoload: waiting for native preview/load saveState={}({save_state_before}) to become idle before Continue row fire -- no SetState5",
                    er_title_flow::game_man_save_state_name(save_state_before),
                ));
            }
            return;
        }
        let (profile_real, profile_map, profile_level, profile_name_len) =
            unsafe { fingerprint_slot_repairing_an_empty_summary(slot) };
        // Consecutive empty-like reads, reset by one real read (the summary may still be filling).
        let empty_ticks = PRODUCT_CONTINUE_EMPTY_PROFILE_TICKS.load(Ordering::SeqCst) as u64;
        let empty_ticks =
            er_title_flow::boot_hold::empty_profile_next_ticks(empty_ticks, profile_real);
        PRODUCT_CONTINUE_EMPTY_PROFILE_TICKS.store(empty_ticks as usize, Ordering::SeqCst);
        if !profile_real {
            let escalated = PRODUCT_CONTINUE_EMPTY_PROFILE_ESCALATED.load(Ordering::SeqCst) != null;
            // A container that says the slot is vacant skips the 1800-tick wait, which only tells a
            // filling summary from a vacant slot. Unreadable (`None`) waits.
            let action = if !escalated && configured_slot_holds_a_character(slot) == Some(false) {
                er_title_flow::boot_hold::EmptyProfileAction::Escalate
            } else {
                er_title_flow::boot_hold::empty_profile_action(
                    empty_ticks,
                    PRODUCT_CONTINUE_WAIT_LOG_TICKS,
                    escalated,
                )
            };
            match action {
                er_title_flow::boot_hold::EmptyProfileAction::Escalate => {
                    // The profile is absent, not filling. The picker's pick supersedes this slot and
                    // retries through the native full-read chain.
                    PRODUCT_CONTINUE_EMPTY_PROFILE_ESCALATED
                        .store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "product-core-autoload: *** GIVING UP on the Continue slot after {empty_ticks} consecutive empty-like ticks (slot={slot} map=0x{profile_map:x} level={profile_level} name_len={profile_name_len} tick={tick}) *** -- this save cannot be loaded; arming the missing-save picker so the user can choose one that can"
                    ));
                    let armed = offer_missing_save_picker(
                        er_save_picker_core::reason::MissingSaveReason::ContinueSlotEmpty,
                    );
                    append_autoload_debug(format_args!(
                        "product-core-autoload: late picker arm requested for slot={slot} map=0x{profile_map:x} level={profile_level} name_len={profile_name_len} -> armed_by_this_call={armed}"
                    ));
                }
                er_title_flow::boot_hold::EmptyProfileAction::Log => {
                    append_autoload_debug(format_args!(
                        "product-core-autoload: Continue slot profile is empty-like (slot={slot} map=0x{profile_map:x} level={profile_level} name_len={profile_name_len}); waiting {empty_ticks}/{} ticks before rejecting this save and arming the missing-save picker -- no native Load Game fallback, no legal-popup auto-accept, no Continue submit, and no input",
                        er_title_flow::boot_hold::EMPTY_PROFILE_ESCALATE_TICKS
                    ));
                }
                er_title_flow::boot_hold::EmptyProfileAction::Wait => {}
            }
            return;
        }
        let Some(action) = (unsafe { product_continue_item_action(base) }) else {
            // The Continue latch cannot be satisfied at the title, so this is the path, not a wait.
            // Its two identifiers name the wrong things (1.16.2 curated dump, 2.7.2.0 addresses):
            //   * 0x140765e80 is an adjustor thunk (`ADD RCX,8 ; JMP 0x1407652c0`) onto a function
            //     that allocates 0xaa0 and constructs CS::BackScreen (a CS::FullScreenMenu) with a
            //     "Fade" proxy, built by the `L"01_900_Black"` factory 0x140765590;
            //   * 0x1407aeb40 is `GLOBAL_CSMenuMan != 0 && !FUN_140765f20(GLOBAL_CSMenuMan)`, a
            //     "menu manager not busy" check stored by the generic MenuWindowJob ctors.
            // (2026-09-05 21:32: 416/416 candidates idle, `native_accept_hits = 0`.)
            // `title_menu_action_ready` is the grounded identification: TitleTopDialog vtable, the
            // [dialog+0xa48] registry, a MenuMemberFuncJob vtable, and a member_fn that reaches the
            // Load-Game dialog factory within six thunk hops; its node fires through the native run
            // 0x1409ac1f0.
            let owner = {
                let latched = TITLE_OWNER_PTR.load(Ordering::SeqCst);
                if latched != null {
                    latched
                } else {
                    TITLE_SETSTATE_TRACE_LAST_OWNER.load(Ordering::SeqCst)
                }
            };
            let node = if owner == null {
                None
            } else {
                unsafe { er_title_flow::title_menu_action_ready(owner, base) }
            };
            match node {
                Some(node) => {
                    unsafe {
                        *((gm + GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_B78_OFFSET) as *mut i32) =
                            slot
                    };
                    unsafe { fire_product_title_load_action(node, base, tick, slot) };
                }
                None => {
                    if tick % PRODUCT_CONTINUE_WAIT_LOG_TICKS == null as u64 {
                        append_autoload_debug(format_args!(
                            "product-core-autoload: waiting for the semantic Load-Game MenuMemberFuncJob node (owner=0x{owner:x} dialog=0x{:x} slot={slot}) -- TitleTopDialog/registry/node/member_fn not all validated yet; the Continue MenuWindowJob latch is unsatisfiable and is no longer waited on",
                            ready.title_dialog
                        ));
                    }
                }
            }
            return;
        };
        unsafe { *((gm + GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_B78_OFFSET) as *mut i32) = slot };
        let set_save_slot: unsafe extern "system" fn(i32) = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(
                    FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
                    "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA",
                ) {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        unsafe { set_save_slot(slot) };
        OWN_STEPPER_EXPECTED_SLOT.store(slot, Ordering::SeqCst);
        OWN_STEPPER_CONFIRMED.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
        OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_NOT_FIRED, Ordering::SeqCst);
        OWN_STEPPER_MOUNT_C30.store(GAME_MAN_C30_UNSET, Ordering::SeqCst);
        OWN_STEPPER_IO_WAS_SET.store(OWN_STEPPER_IO_WAS_SET_NO, Ordering::SeqCst);
        let Some(result_mode) = (unsafe { submit_native_continue_item_action(action, base) })
        else {
            return;
        };
        let save_state = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        let save_slot = read_i32(GAME_MAN_SAVE_SLOT_AC0_OFFSET);
        let requested_slot = read_i32(GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_B78_OFFSET);
        let loaded_map = read_i32(GAME_MAN_STAY_IN_MULTIPLE_AREA_BLOCK_ID_C30_OFFSET);
        let (fp_real, fp_level, fp_name_len) = unsafe { char_fingerprint(base) };
        append_autoload_debug(format_args!(
            "product-core-autoload: *** SUBMITTED native Continue MenuWindowJob result mode={result_mode} submit=0x{:x}(result=0x{:x}, result_vt=0x{:x}, item=0x{:x}, functor=0x{:x}, docall=0x{:x}) after set_save_slot({slot}) requestedSaveSlotLoadIndex={requested_slot} saveSlot={save_slot} stayInMultipleAreaBlockId=0x{loaded_map:x} saveState={}({save_state}) fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) dialog=0x{:x} menu_latch={} tick={tick} -- no input/direct_load/direct_build/raw deserialize/direct_confirm ***",
            er_game_base::mem::game_data_addr(
                base,
                MENU_WINDOW_CLOSE_WITH_FAILED_RVA,
                "MENU_WINDOW_CLOSE_WITH_FAILED_RVA"
            ),
            action.result,
            action.result_vt,
            action.item,
            action.functor,
            action.do_call,
            er_title_flow::game_man_save_state_name(save_state),
            ready.title_dialog,
            ready.menu_opened_latch
        ));
        timeline_event(
            "T_native_continue_action",
            tick,
            format_args!(
                "slot={slot} item=0x{:x} result=0x{:x} saveState={save_state}",
                action.item, action.result
            ),
        );
        FULLREAD_DRAIN_WAITS.store(null, Ordering::SeqCst);
        FULLREAD_PHASE.store(FULLREAD_PHASE_GUARD, Ordering::SeqCst);
        return;
    }

    if phase == FULLREAD_PHASE_GUARD {
        let expected = OWN_STEPPER_EXPECTED_SLOT.load(Ordering::SeqCst);
        let save_slot = read_i32(GAME_MAN_SAVE_SLOT_AC0_OFFSET);
        let loaded_map = read_i32(GAME_MAN_STAY_IN_MULTIPLE_AREA_BLOCK_ID_C30_OFFSET);
        let save_state = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        let latched_loaded_map = OWN_STEPPER_MOUNT_C30.load(Ordering::SeqCst);
        let deser_ok = OWN_STEPPER_DESER_FIRED.load(Ordering::SeqCst) == OWN_STEPPER_DESER_FIRED_OK;
        let (fp_real, fp_level, fp_name_len) = unsafe { char_fingerprint(base) };
        let slot_identity = unsafe { requested_slot_identity(expected, loaded_map) };
        let waits = FULLREAD_DRAIN_WAITS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst) as u64;
        let loaded_map_available = loaded_map == latched_loaded_map
            && loaded_map != GAME_MAN_C30_UNSET
            && loaded_map != PRODUCT_CONTINUE_C30_ZERO;
        let loaded_map_sane =
            loaded_map_available && (loaded_map != GAME_MAN_NEWGAME_DEFAULT_MAP || fp_real);
        let loaded_map_loaded =
            loaded_map != GAME_MAN_C30_UNSET && loaded_map != PRODUCT_CONTINUE_C30_ZERO;
        let loaded_map_loaded_sane =
            loaded_map_loaded && (loaded_map != GAME_MAN_NEWGAME_DEFAULT_MAP || fp_real);
        let new_game_flag =
            unsafe { safe_read_usize(owner + TITLE_OWNER_NEW_GAME_FLAG_284_OFFSET) }
                .map(|v| v as u8)
                .unwrap_or(PRODUCT_CONTINUE_NEW_GAME_BLOCKED);
        let commit = native_fullread_commit_enabled();
        let save_state_idle = save_state == OWN_STEPPER_B80_IDLE;
        let save_state_modal_wait = save_state == PRODUCT_CONTINUE_B80_MODAL_WAIT;
        let native_confirmed =
            OWN_STEPPER_CONFIRMED.load(Ordering::SeqCst) != TITLE_OWNER_SCAN_START_ADDRESS;
        let modal_disable_ready = commit
            && !native_confirmed
            && save_state_modal_wait
            && fp_real
            && slot_identity.matches
            && save_slot == expected
            && expected != OWN_STEPPER_SLOT_NONE
            && loaded_map_loaded_sane
            && new_game_flag == FULLREAD_OWNER_NEW_GAME_OK;
        if modal_disable_ready {
            let shim = &raw mut OWN_STEPPER_SHIM;
            unsafe { (*shim)[OWN_STEPPER_SHIM_OWNER_IDX] = owner };
            let shim_ptr = shim as usize;
            let confirm: unsafe extern "system" fn(usize) = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(CONTINUE_CONFIRM_RVA, "CONTINUE_CONFIRM_RVA") {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            append_autoload_debug(format_args!(
                "product-core-autoload: MODAL-CONFIRM-DISABLED loaded evidence saveSlot={save_slot} expected={expected} stayInMultipleAreaBlockId=0x{loaded_map:x} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) slot_identity=true(profile=0x{:x} profile_map=0x{:x} profile_level={} profile_name_len={}) saveState={}({save_state}) owner+0x284={new_game_flag} -> continue_confirm shim=0x{shim_ptr:x} owner=0x{owner:x} (no confirm input)",
                slot_identity.profile_summary,
                slot_identity.profile_map,
                slot_identity.profile_level,
                slot_identity.profile_name_len,
                er_title_flow::game_man_save_state_name(save_state),
            ));
            timeline_event(
                "T_modal_confirm_disabled",
                tick,
                format_args!(
                    "saveSlot={save_slot} stayInMultipleAreaBlockId=0x{loaded_map:x} saveState={save_state}"
                ),
            );
            unsafe { confirm(shim_ptr) };
            OWN_STEPPER_CONFIRMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "product-core-autoload: STAGE2-SETSTATE5 fired via disabled modal confirm owner=0x{owner:x} -- native pump now streams the real world"
            ));
        }
        let native_confirmed =
            OWN_STEPPER_CONFIRMED.load(Ordering::SeqCst) != TITLE_OWNER_SCAN_START_ADDRESS;
        let proceed = commit
            && (deser_ok || modal_disable_ready)
            && native_confirmed
            && fp_real
            && slot_identity.matches
            && save_slot == expected
            && expected != OWN_STEPPER_SLOT_NONE
            && (loaded_map_sane || loaded_map_loaded_sane)
            && (save_state_idle || modal_disable_ready)
            && new_game_flag == FULLREAD_OWNER_NEW_GAME_OK;
        if waits % PRODUCT_CONTINUE_WAIT_LOG_TICKS == null as u64 || proceed {
            append_autoload_debug(format_args!(
                "product-core-autoload: Continue post-click GUARD waits={waits} commit={commit} deser_ok={deser_ok} native_confirmed={native_confirmed} saveSlot={save_slot} expected={expected} stayInMultipleAreaBlockId=0x{loaded_map:x} latched=0x{latched_loaded_map:x} loaded_map_sane={loaded_map_sane} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) slot_identity={} profile=0x{:x} profile_map=0x{:x} profile_level={} profile_name_len={} pgd_level={} pgd_name_len={} owner+0x284={new_game_flag} saveState={}({save_state}) proceed={proceed} -- waiting for requested-slot native saveState/loaded-map writer + native continue_confirm/SetState5",
                slot_identity.matches,
                slot_identity.profile_summary,
                slot_identity.profile_map,
                slot_identity.profile_level,
                slot_identity.profile_name_len,
                slot_identity.pgd_level,
                slot_identity.pgd_name_len,
                er_title_flow::game_man_save_state_name(save_state),
            ));
        }
        if !proceed {
            if waits >= FULLREAD_DRAIN_MAX {
                append_autoload_debug(format_args!(
                    "product-core-autoload: Continue post-click GUARD timeout waits={waits} commit={commit} deser_ok={deser_ok} saveSlot={save_slot} expected={expected} stayInMultipleAreaBlockId=0x{loaded_map:x} latched=0x{latched_loaded_map:x} loaded_map_sane={loaded_map_sane} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) slot_identity={} profile=0x{:x} profile_map=0x{:x} profile_level={} profile_name_len={} pgd_level={} pgd_name_len={} owner+0x284={new_game_flag} saveState={}({save_state}) -- DONE (NO SetState5)",
                    slot_identity.matches,
                    slot_identity.profile_summary,
                    slot_identity.profile_map,
                    slot_identity.profile_level,
                    slot_identity.profile_name_len,
                    slot_identity.pgd_level,
                    slot_identity.pgd_name_len,
                    er_title_flow::game_man_save_state_name(save_state),
                ));
                FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
                OWN_STEPPER_PHASE.store(OWN_STEPPER_PHASE_DONE, Ordering::SeqCst);
            }
            return;
        }
        append_autoload_debug(format_args!(
            "product-core-autoload: STAGE2-MOUNT-COMMIT native Continue row guard pass saveSlot={save_slot} expected={expected} stayInMultipleAreaBlockId=0x{loaded_map:x} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) slot_identity=true owner+0x284={new_game_flag} saveState={}({save_state}) -- native continue_confirm/SetState5 already fired",
            er_title_flow::game_man_save_state_name(save_state),
        ));
        timeline_event(
            "T_playgame",
            tick,
            format_args!("saveSlot={save_slot} stayInMultipleAreaBlockId=0x{loaded_map:x}"),
        );
        FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
        OWN_STEPPER_PHASE.store(OWN_STEPPER_PHASE_DONE, Ordering::SeqCst);
    }
}
pub(crate) unsafe fn fire_product_title_load_action(
    action: MenuActionNode,
    base: usize,
    tick: u64,
    slot: i32,
) {
    if OWN_STEPPER_TITLE_FIRED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        != TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let node = action.node;
    let node_vt = action.node_vt;
    let member_dialog = action.member_dialog;
    let member_fn = action.member_fn;
    let member_adjust = action.member_adjust;
    let window_item = action.window_item;
    OWN_STEPPER_EXPECTED_SLOT.store(slot, Ordering::SeqCst);
    OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_NOT_FIRED, Ordering::SeqCst);
    OWN_STEPPER_MOUNT_C30.store(GAME_MAN_C30_UNSET, Ordering::SeqCst);
    OWN_STEPPER_IO_WAS_SET.store(OWN_STEPPER_IO_WAS_SET_NO, Ordering::SeqCst);
    OWN_STEPPER_DIALOG.store(null, Ordering::SeqCst);
    OWN_STEPPER_SELECTOR_STEP.store(null, Ordering::SeqCst);
    OWN_STEPPER_SELECTOR_CTX.store(null, Ordering::SeqCst);
    reset_phase_timer(&OWN_STEPPER_S2_PHASE_STARTED_MS);
    // Checked before it becomes a function pointer: `game_data_addr` answers 0 off 2.7.2.0.
    let run_addr = er_game_base::mem::game_data_addr(
        base,
        MENU_MEMBER_FUNC_JOB_RUN_RVA,
        "MENU_MEMBER_FUNC_JOB_RUN_RVA",
    );
    if run_addr == null {
        append_autoload_debug(format_args!(
            "product-core-autoload: native TitleTopDialog Load-Game run REFUSED for this build (MENU_MEMBER_FUNC_JOB_RUN_RVA is a 2.7.2.0 rva and the running build is not 2.7.2.0) node=0x{node:x} slot={slot} tick={tick} -- NOT firing; the one-shot is consumed because a refusal does not become a hit on a later tick"
        ));
        return;
    }
    let run: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(run_addr) };
    append_autoload_debug(format_args!(
        "product-core-autoload: *** FIRING native TitleTopDialog Load-Game run 0x{run_addr:x}(rcx=node=0x{node:x}) vt=0x{node_vt:x} member_dialog=0x{member_dialog:x} member_fn=0x{member_fn:x} member_adjust=0x{member_adjust:x} window_item=0x{window_item:x} slot={slot} tick={tick} -- no direct_build/forged ctx ***"
    ));
    timeline_event(
        "T_native_load_action",
        tick,
        format_args!("node=0x{node:x} member_fn=0x{member_fn:x}"),
    );
    unsafe { run(node) };
    append_autoload_debug(format_args!(
        "product-core-autoload: native TitleTopDialog Load-Game run returned; waiting for ProfileLoadDialog factory hook capture"
    ));
}
/// Seed a `CS::ProfileSummary` slot from the staged save file (the retired staged-save probe path).
#[allow(dead_code)] // kept for the RE it encodes: ProfileSummary slot layout, FaceData::CopyFromBuffer, ChrAsm copy
unsafe fn seed_profile_summary_slot_from_staged_save(
    base: usize,
    profile_summary: usize,
    slot: i32,
) -> bool {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const SAVE_BODY_PLAYER_GAME_DATA_OFFSET: usize = 0xebae;
    // ProfileSummary slot layout: `FaceData` wrapper at slot+0x38, inner `FaceDataBuffer` (`FACE`
    // magic) at slot+0x40. The staged SL2's inner buffer matches the native row but its wrapper
    // header does not (row dumps 2026-06-27), so mirror `FUN_14025f9b0` and call
    // `FaceData::CopyFromBuffer` (FACE_DATA_COPY_FROM_BUFFER_RVA) rather than memcpy the wrapper.
    // The native row builder passes slot+0x1a8 to the equipment copy (CHR_ASM_COPY_RVA).
    if profile_summary == NULL
        || slot < OWN_STEPPER_SLOT_ZERO
        || slot as usize >= TITLE_PROFILE_SLOT_COUNT
    {
        return false;
    }
    let Some(save_path) = configured_or_default_save_file() else {
        append_autoload_debug(format_args!(
            "native-profile-capture: ProfileSummary seed unavailable -- no configured save_file and no active default save"
        ));
        return false;
    };
    let Ok(mut save_bytes) = fs::read(&save_path) else {
        append_autoload_debug(format_args!(
            "native-profile-capture: staged ProfileSummary seed failed to read '{}'",
            save_path.display()
        ));
        return false;
    };
    normalize_save_bytes_to_active_steam_id(base, &mut save_bytes, "native-profile-capture-seed");
    let Ok(body) = er_save_loader::bnd4::slot_body(&save_bytes, slot as usize) else {
        append_autoload_debug(format_args!(
            "native-profile-capture: staged ProfileSummary seed failed to locate USER_DATA{slot:03} in '{}'",
            save_path.display()
        ));
        return false;
    };
    let min_name_len =
        SAVE_BODY_PLAYER_GAME_DATA_OFFSET + PGD_NAME_9C_OFFSET + PROFILE_SUMMARY_NAME_BYTES;
    let min_face_len = SAVE_BODY_PLAYER_GAME_DATA_OFFSET
        + PGD_FACE_DATA_OFFSET
        + FACE_DATA_BUFFER_OFFSET
        + FACE_DATA_BUFFER_TOTAL_SIZE;
    let min_chr_asm_len = SAVE_BODY_PLAYER_GAME_DATA_OFFSET
        + PGD_EQUIP_GAME_DATA_OFFSET
        + EQUIP_GAME_DATA_CHR_ASM_OFFSET
        + CHR_ASM_SIZE;
    if body.len() < min_name_len || body.len() < min_face_len || body.len() < min_chr_asm_len {
        append_autoload_debug(format_args!(
            "native-profile-capture: staged ProfileSummary seed body too short len={} for PGD offset 0x{SAVE_BODY_PLAYER_GAME_DATA_OFFSET:x} required_name=0x{min_name_len:x} required_face=0x{min_face_len:x} required_chr_asm=0x{min_chr_asm_len:x}",
            body.len()
        ));
        return false;
    }
    let pgd = body
        .as_ptr()
        .wrapping_add(SAVE_BODY_PLAYER_GAME_DATA_OFFSET) as usize;
    let slot_data = profile_summary_record_address(profile_summary, slot as usize);
    unsafe {
        core::ptr::write_bytes(slot_data as *mut u8, 0, PROFILE_SUMMARY_RECORD_STRIDE);
        core::ptr::copy_nonoverlapping(
            (pgd + PGD_NAME_9C_OFFSET) as *const u8,
            slot_data as *mut u8,
            PROFILE_SUMMARY_NAME_BYTES,
        );
        *(slot_data.wrapping_add(PROFILE_SUMMARY_LEVEL_OFFSET) as *mut i32) =
            *((pgd + PGD_LEVEL_68_OFFSET) as *const i32);
        *(slot_data.wrapping_add(PROFILE_SUMMARY_PLAYTIME_OFFSET) as *mut u32) = 0;
        *(slot_data.wrapping_add(PROFILE_SUMMARY_RUNE_MEMORY_OFFSET) as *mut i32) =
            *((pgd + PGD_RUNE_MEMORY_70_OFFSET) as *const i32);
        let copy_face_data_from_buffer: unsafe extern "system" fn(usize, usize) =
            std::mem::transmute(
                match crate::gated_game_fn(
                    FACE_DATA_COPY_FROM_BUFFER_RVA,
                    "FACE_DATA_COPY_FROM_BUFFER_RVA",
                ) {
                    Some(address) => address,
                    None => return false,
                },
            );
        let copy_chr_asm: unsafe extern "system" fn(usize, usize) -> usize = std::mem::transmute(
            match crate::gated_game_fn(CHR_ASM_COPY_RVA, "CHR_ASM_COPY_RVA") {
                Some(address) => address,
                None => return false,
            },
        );
        copy_face_data_from_buffer(
            slot_data.wrapping_add(PROFILE_SUMMARY_FACE_DATA_OFFSET),
            pgd + PGD_FACE_DATA_OFFSET + FACE_DATA_BUFFER_OFFSET,
        );
        copy_chr_asm(
            slot_data.wrapping_add(PROFILE_SUMMARY_CHR_ASM_OFFSET),
            pgd + PGD_EQUIP_GAME_DATA_OFFSET + EQUIP_GAME_DATA_CHR_ASM_OFFSET,
        );
        *(slot_data.wrapping_add(PROFILE_SUMMARY_GENDER_OFFSET) as *mut u8) =
            *((pgd + PGD_GENDER_BE_OFFSET) as *const u8);
        *(slot_data.wrapping_add(PROFILE_SUMMARY_ARCHETYPE_OFFSET) as *mut u8) =
            *((pgd + PGD_ARCHETYPE_BF_OFFSET) as *const u8);
        *(slot_data.wrapping_add(PROFILE_SUMMARY_STARTING_GIFT_OFFSET) as *mut u8) =
            *((pgd + PGD_STARTING_GIFT_C3_OFFSET) as *const u8);
        *(slot_data.wrapping_add(PROFILE_SUMMARY_FIELD_C4_OFFSET) as *mut u8) =
            *((pgd + 0xc4) as *const u8);
        *(profile_summary.wrapping_add(PROFILE_SUMMARY_ACTIVE_FLAGS_OFFSET + slot as usize)
            as *mut u8) = 1;
    }
    let level = unsafe { *((slot_data + PROFILE_SUMMARY_LEVEL_OFFSET) as *const i32) };
    append_autoload_debug(format_args!(
        "native-profile-capture: staged ProfileSummary seed wrote slot={slot} from '{}' pgd_off=0x{SAVE_BODY_PLAYER_GAME_DATA_OFFSET:x} slot_data=0x{slot_data:x} level={level} (scalar + native FaceData::CopyFromBuffer + native ChrAsm copy)",
        save_path.display()
    ));
    true
}
