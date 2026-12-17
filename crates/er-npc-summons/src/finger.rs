//! The Duelist's Furled Finger, turned into "pick an NPC to duel".
//!
//! Static RE (bd `duelist-finger-use-path-1171-2026-10-06`, names from the 1.16.2 dump): goods 101
//! applies SpEffect 10; `PlayerIns::UpdateMultiplayData` then calls
//! `PlayerIns::StartMultiplayProcedureWithMountData(player, MultiplayType)` with type 2
//! (`RED_SUMMON`), which builds the sign and sends the request. Goods 100 arrives with type 0 and
//! invasion fingers never with 2.
//!
//! * `StartMultiplayProcedureWithMountData`: type 2 with duels enabled skips the original and
//!   raises [`take_finger_use`], which opens the picker.
//! * `CanUseGoods` (shared seven-argument union, also answered by `er-invasion-warp`): row 101's
//!   `disable_offline` refuses it offline; with duels enabled that refusal becomes a permission
//!   only where the red-sign term and `CanStartMultiplay` both pass.

#![cfg(windows)]

use core::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

use er_game_base::mem::{game_rva_for_hook, game_rva_named};
use er_hook::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};

use crate::addr::{CAN_START_MULTIPLAY, RED_SIGN_TERM};
use crate::log::summons_log;

/// `PlayerIns::StartMultiplayProcedureWithMountData(PlayerIns*, MultiplayType)`, 2.7.2.0 rva.
const START_MULTIPLAY_PROCEDURE: u32 = 0x0065_9ab0;
/// `CS::CanUseGoods`, 2.7.2.0 rva (`.pdata` length `0x169c`). The hook API audits a
/// runtime-derived entry against the running image's own function table, as `er-invasion-warp`
/// does; it resolves through `game_rva_named`, which refuses it on any other build.
const CAN_USE_GOODS: u32 = er_game_base::rva::CAN_USE_GOODS_RVA as u32;

/// `MultiplayType` of the Duelist's Furled Finger.
const RED_SUMMON: u8 = 2;
/// `EquipParamGoods` row of the Duelist's Furled Finger.
const DUELIST_FURLED_FINGER: usize = 101;

static DUELS_ENABLED: AtomicBool = AtomicBool::new(false);
static FINGER_USED: AtomicBool = AtomicBool::new(false);
static ORIG_START: AtomicUsize = AtomicUsize::new(0);
static ORIG_CAN_USE_GOODS: AtomicUsize = AtomicUsize::new(0);

type StartFn = unsafe extern "system" fn(usize, u8);

/// Follow the config's `[duel] enabled`.
pub(crate) fn set_enabled(enabled: bool) {
    DUELS_ENABLED.store(enabled, Ordering::Release);
}

/// Whether the finger was used since the last call.
pub(crate) fn take_finger_use() -> bool {
    FINGER_USED.swap(false, Ordering::AcqRel)
}

unsafe extern "system" fn start_multiplay_detour(player: usize, multiplay_type: u8) {
    if multiplay_type == RED_SUMMON && DUELS_ENABLED.load(Ordering::Acquire) {
        FINGER_USED.store(true, Ordering::Release);
        return;
    }
    let original = ORIG_START.load(Ordering::Acquire);
    if original != 0 {
        // SAFETY: the trampoline of the function this replaces.
        let original: StartFn = unsafe { core::mem::transmute(original) };
        unsafe { original(player, multiplay_type) };
    }
}

/// `CanUseGoods(goodsId, player, ...)`, seven integer arguments, called through the union chain.
unsafe extern "system" fn can_use_goods_hook(
    goods_id: usize,
    player: usize,
    special_effect: usize,
    chr_type: usize,
    right_weapon: usize,
    left_weapon: usize,
    cannot_consume_for_repair: usize,
) -> usize {
    let original = ORIG_CAN_USE_GOODS.load(Ordering::Acquire);
    if original == 0 {
        return 0;
    }
    // SAFETY: the slot holds the game trampoline or the next union handler, both `UnionFn7`.
    let original = unsafe { core::mem::transmute::<usize, er_hook::UnionFn7>(original) };
    let verdict = unsafe {
        original(
            goods_id,
            player,
            special_effect,
            chr_type,
            right_weapon,
            left_weapon,
            cannot_consume_for_repair,
        )
    };
    if verdict == 0 && goods_id == DUELIST_FURLED_FINGER && DUELS_ENABLED.load(Ordering::Acquire) {
        return usize::from(summoning_allowed_here(player));
    }
    verdict
}

/// `FUN_140658290` / `WorldChrManImp::CanStartMultiplay`: both `bool(this)`.
type TermFn = unsafe extern "system" fn(usize) -> u8;

/// The last answer [`summoning_allowed_here`] logged: 0 none yet, else `1 + red + 2 * multiplay`.
static LAST_TERMS: AtomicU8 = AtomicU8::new(0);

fn term(rva: u32, what: &'static str, this: usize) -> Option<bool> {
    let address = game_rva_named(rva, what).ok()?;
    // SAFETY: both terms are `bool(this)` predicates the game calls from `CanUseGoods`.
    let call: TermFn = unsafe { core::mem::transmute(address) };
    Some(unsafe { call(this) } != 0)
}

/// Whether the finger may be used although the game refused it: the red-sign term (red-sign bit,
/// safe position, world and play-region limits) and `WorldChrManImp::CanStartMultiplay` both pass,
/// so only the offline refusal is lifted. Live 2026-10-06 in the open world under Seamless: both
/// true.
fn summoning_allowed_here(player: usize) -> bool {
    let red = term(RED_SIGN_TERM, "RED_SIGN_TERM", player);
    let multiplay = crate::game::world_chr_man()
        .and_then(|wcm| term(CAN_START_MULTIPLAY, "CAN_START_MULTIPLAY", wcm));
    let (Some(red), Some(multiplay)) = (red, multiplay) else {
        if LAST_TERMS.swap(u8::MAX, Ordering::AcqRel) != u8::MAX {
            summons_log(format_args!(
                "finger: goods 101 refused -- a term could not be asked (red-sign term {red:?}, \
                 CanStartMultiplay {multiplay:?})"
            ));
        }
        return false;
    };
    let code = 1 + u8::from(red) + 2 * u8::from(multiplay);
    if LAST_TERMS.swap(code, Ordering::AcqRel) != code {
        let refusing = match (red, multiplay) {
            (true, true) => "none, offered",
            (false, true) => "the red-sign term",
            (true, false) => "CanStartMultiplay",
            (false, false) => "the red-sign term and CanStartMultiplay",
        };
        summons_log(format_args!(
            "finger: goods 101 -- red-sign term {red}, CanStartMultiplay {multiplay}; refused by \
             {refusing}"
        ));
    }
    red && multiplay
}

/// Install both hooks. Called once, from the install thread.
pub(crate) fn install() {
    // SAFETY: MinHook init is idempotent across DLLs.
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            summons_log(format_args!("finger: MH_Initialize failed: {status:?}"));
            return;
        }
    }
    match game_rva_for_hook(START_MULTIPLAY_PROCEDURE) {
        Ok(target) => {
            // SAFETY: `start_multiplay_detour` has the target's signature.
            match unsafe {
                MhHook::new(target as *mut c_void, start_multiplay_detour as *mut c_void)
            } {
                Ok(hook) => {
                    ORIG_START.store(hook.trampoline() as usize, Ordering::Release);
                    let applied = unsafe { hook.queue_enable() }.is_ok()
                        && unsafe { MH_ApplyQueued() } == MH_STATUS::MH_OK;
                    // `MhHook` has no `Drop`: the detour stays installed for the process lifetime.
                    summons_log(format_args!(
                        "finger: StartMultiplayProcedureWithMountData @0x{target:x} hooked: {applied}"
                    ));
                }
                Err(status) => summons_log(format_args!(
                    "finger: StartMultiplayProcedureWithMountData @0x{target:x} refused: \
                     {status:?}; the Duelist's Furled Finger keeps its vanilla behaviour"
                )),
            }
        }
        Err(why) => summons_log(format_args!("finger: no game module: {why}")),
    }
    match game_rva_named(CAN_USE_GOODS, "CAN_USE_GOODS") {
        // SAFETY: a seven-argument handler on the seven-argument target; the handler calls the
        // slot through `UnionFn7`.
        Ok(entry) => match unsafe {
            er_hook::register_union_hook7_runtime_derived(
                entry,
                can_use_goods_hook as er_hook::UnionFn7,
                &ORIG_CAN_USE_GOODS,
            )
        } {
            Ok(()) => summons_log(format_args!(
                "finger: CanUseGoods @0x{entry:x} answered for goods 101 while duels are enabled"
            )),
            Err(status) => summons_log(format_args!(
                "finger: CanUseGoods @0x{entry:x} refused: {status:?}; offline the finger stays \
                 greyed"
            )),
        },
        Err(why) => summons_log(format_args!(
            "finger: CanUseGoods not hooked ({why}); offline the finger stays greyed"
        )),
    }
}
