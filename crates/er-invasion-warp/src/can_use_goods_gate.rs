//! The vanilla invasion fingers, made usable by answering the gate instead of rewriting the param.
//!
//! No param row is written: clearing `disable_offline` on the finger rows changes `lobby_key`
//! (`sha256(B + A + SALT32)`, `B` fingerprinting the loaded param data, not `regulation.bin`).
//! Measured 2026-09-16: shipped `0x63/0xe3/0x63` give `B = 76DFB8C5A838F5A3`, cleared
//! `0x43/0xc3/0x43` give `B = 76DFB8C5A838F603`, a key nobody else has. Instead this overrides
//! `CS::CanUseGoods`' return value for the three finger row ids.
//!
//! Arxan stubs the entry (`jmp rel32`, bytes `5..` match the image), which
//! `er_hook::register_union_hook7_runtime_derived` follows; the target takes seven parameters.
//!
//! The original runs first and every allowing verdict is kept. The refusal is also kept while
//! `CSSessionManager->lobbyState` is `Client` (already in another world), and only then: a search
//! sits in `None` or `Joining`, where pressing the finger again cancels and toggles the mode.
//!
//! The region term: Seamless makes zones invadable that vanilla flags off, and `CanUseGoods` is the
//! one gate all three item callers share (`GetSelectedGoodsUseAnim`, `IsItemUsable`,
//! `CanMainPlayerUseGoods`). `CS::PlayerIns::CanUseBreakInItem` (2.7.2.0 `0x140658200`, 1.17.1
//! `0x140657d50`) bundles it with two other terms. Measured live 2026-09-18 walking between two
//! regions with `scripts/frida/breakin-region-gate.js`:
//!
//! ```text
//! region 1400011  IsInSafePosRange=1 CanStartBreakIn=1 IsBreakInLimited=1 CanUseBreakInItem=1
//! region 1400000  IsInSafePosRange=1 CanStartBreakIn=0 IsBreakInLimited=0 CanUseBreakInItem=0
//! ```
//!
//! Exactly one term moves; `CanStartBreakIn` collapses only because it asks the same region
//! predicate about `FieldArea->playRegionParamId`. The region term is answered upstream by
//! [`crate::break_in_region_gate`]. `IsBreakInLimitedByEventFlagId` (1.17.1 `0xa61980`) has a third
//! caller at `0x140a04c25` (function `0x140a04b4a`, 1.17.1) that this mod has not read.

use core::sync::atomic::{AtomicUsize, Ordering};

#[cfg(windows)]
use er_game_base::mem::game_rva_named;

/// `CS::CanUseGoods` on 2.7.2.0 (1.17.1 `0x14068ee60`, 1.16.2 `0x14068e010`).
///
/// All four functions here are 2.7.2.0 rvas (`game_rva_named` refuses other builds), carried from
/// 1.17.1 and compared byte for byte: three share the 24 opening bytes and `.pdata` length, and
/// `GetPartyMemberInfo` differs only in its rip displacement to `GLOBAL_GameMan` (`0x143d709a8`).
/// `CanUseGoods` calls the others at `0x14068f4ac` and `0x14068f4b4`, landing on `0x14067b5d0` and
/// `0x1409fab60`.
const CAN_USE_GOODS_RVA: u32 = er_game_base::rva::CAN_USE_GOODS_RVA as u32;

/// The three `EquipParamGoods` rows Seamless greys out, from the decompile's own branch:
/// `uVar31 == 0x66 || uVar31 - 0x6f < 2`.
const BLOODY_FINGER: usize = 102;
const FESTERING_BLOODY_FINGER: usize = 111;
const RECUSANT_FINGER: usize = 112;

/// `CS::PlayerIns::CanUseBreakInItem` on 2.7.2.0 (1.17.1 `0x140657d50`, 1.16.2 `0x140656f00`) --
/// the engine's own answer to "may this player use an invasion item right now".
///
/// `0x140657d50` in `eldenring-deobf-1.17.1.bin` is instruction-for-instruction the 1.16.2
/// function bar rip displacements; the 2.7.2.0 body opens with the same 24 bytes. Its region term
/// is answered upstream by [`crate::break_in_region_gate`], since the engine re-asks it while the
/// invasion runs.
const CAN_USE_BREAK_IN_ITEM_RVA: u32 = 0x65_8200;

/// `PlayerIns->playRegionId`, from `CanUseBreakInItem`'s own `lea rcx,[rbx+0x6e8]` at
/// `0x140658269` (1.17.1 `0x140657db9`). Read only for the log line.
const PLAYER_INS_PLAY_REGION_ID_OFFSET: usize = 0x6e8;

/// `CS::GetPartyMemberInfo` on 2.7.2.0 -- `return GLOBAL_GameMan->partyMemberInfo`, 15 bytes. From
/// the call site: 2.7.2.0 `0x14068f4ac` is `call 0x14067b5d0` (1.17.1 `0x14068effc` -> `0x14067b120`,
/// 1.16.2 `0x14068e1ac` -> `0x14067a2d0`).
const GET_PARTY_MEMBER_INFO_RVA: u32 = 0x67_b5d0;

/// `CS::PartyMemberInfo::HasNonNPCPhantoms` on 2.7.2.0 -- "are there other real players in my
/// world".
///
/// ```text
/// HasNonNPCPhantoms(p) = p->sessionPlayerCount >= 2
///                     || SummoningFrame::HasNonNPCPhantoms(frame over CSEventMan's SosSignMan)
/// ```
///
/// It moved `+0x12e0` while its neighbours moved `+0xe50` (a signature search answered
/// `UNRESOLVED` over 143 matches), so it is taken from the call site: 1.16.2 `0x14068e1b4` is
/// `call 0x1409f93c0`, 1.17.1 `0x14068f004` is `call 0x1409fa6a0`, twenty bytes either side
/// identical; on 2.7.2.0 the call sits at `0x14068f4b4`. All three 1.17.1 addresses were called
/// live through Frida on run `br-20260917-190536-c9d4` (ten messages over 83 seconds, none
/// faulting).
const PARTY_HAS_NON_NPC_PHANTOMS_RVA: u32 = 0x9f_ab60;

/// `bool CanUseBreakInItem(PlayerIns *player)` -- one argument in `rcx`, `al` out.
type CanUseBreakInItemFn = unsafe extern "system" fn(usize) -> bool;

/// `PartyMemberInfo *GetPartyMemberInfo(void)`.
type GetPartyMemberInfoFn = unsafe extern "system" fn() -> usize;

/// `bool HasNonNPCPhantoms(PartyMemberInfo *info)`.
type HasNonNpcPhantomsFn = unsafe extern "system" fn(usize) -> bool;

/// Trampoline to the original `CanUseGoods`, or the next handler in the union chain.
static ORIG_CAN_USE_GOODS: AtomicUsize = AtomicUsize::new(0);

/// Refusals turned into permissions, and refusals kept because the player was already connected.
static FORCED: AtomicUsize = AtomicUsize::new(0);
static LEFT_REFUSED_WHILE_CONNECTED: AtomicUsize = AtomicUsize::new(0);
/// Refusals kept because the engine's own break-in predicate said no.
static LEFT_REFUSED_BY_BREAK_IN_TERM: AtomicUsize = AtomicUsize::new(0);
/// Refusals kept because the player's own world has other real players in it.
static LEFT_REFUSED_WHILE_HOSTING: AtomicUsize = AtomicUsize::new(0);

/// Whether a goods row is one of the three this opens.
fn is_invasion_finger(goods_id: usize) -> bool {
    matches!(
        goods_id,
        BLOODY_FINGER | FESTERING_BLOODY_FINGER | RECUSANT_FINGER
    )
}

/// Whether the engine reports the player is in another world as a client right now. `None` when
/// the manager cannot be read, which the caller treats as "not connected".
#[cfg(windows)]
fn connected_as_client() -> Option<bool> {
    use er_invasion_warp_core::join_progress::lobby_state;
    use er_invasion_warp_core::warp::{SESSION_LOBBY_STATE_OFFSET, SESSION_MANAGER_GLOBAL_RVA};

    let base = er_game_base::mem::game_module_base().ok()?;
    // SAFETY: fault-tolerant read of a game global through the checked resolver.
    let manager = unsafe {
        er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            SESSION_MANAGER_GLOBAL_RVA,
            "SESSION_MANAGER_GLOBAL_RVA",
        ))
    }?;
    if manager == 0 {
        return None;
    }
    // SAFETY: fault-tolerant read of one int inside the manager the global just named.
    let state = unsafe { er_game_base::mem::safe_read_i32(manager + SESSION_LOBBY_STATE_OFFSET) }?;
    Some(state == lobby_state::CLIENT)
}

/// Ask the engine whether this player may use a break-in item. A reproduction minus the region
/// calls opened the item while the engine cancelled the invasion (run `br-20260918-185924-8a9e`,
/// network message `2200200`, "Invasion canceled"); the region is answered for every caller by
/// [`crate::break_in_region_gate`]. The terms, from the 1.17.1 disassembly:
///
/// ```text
/// CanUseBreakInItem(p) = IsInSafePosRange(p)
///                     && CanStartBreakIn(WorldChrMan)
///                     && IsBreakInLimitedByEventFlagId(&p->playRegionId)
///
/// CanStartBreakIn(w)   = w->mainPlayerIns != null
///                     && !HasSpecialEffectWithStateInfo(sp, 0x1a2)
///                     && IsBreakInLimitedByEventFlagId(FieldArea->playRegionParamId)
/// ```
///
/// State info `0x1a2` is not the world-open bit: it sits byte-identically in `CanStartMultiplay`
/// and `CanStartBreakIn`, and what it is has not been read, so it may still refuse.
///
/// `None` when nothing can be read, which callers treat as "do not let this decide".
/// `CanStartBreakIn` reads `GLOBAL_WorldChrMan` through `FD4Singleton`, which `DLPanic`s on null,
/// so the global is checked first (the engine never calls it where `CanStartMultiplay` refused).
#[cfg(windows)]
fn can_use_break_in_item(player: usize) -> Option<bool> {
    if player == 0 {
        return None;
    }
    let base = er_game_base::mem::game_module_base().ok()?;
    // SAFETY: fault-tolerant read of a game global through the checked resolver, which answers 0
    // for this 2.7.2.0 rva on any other build.
    let world_chr_man = unsafe {
        er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            er_game_base::rva::WORLD_CHR_MAN_GLOBAL_RVA,
            "WORLD_CHR_MAN_GLOBAL_RVA",
        ))
    }?;
    if world_chr_man == 0 {
        return None;
    }
    let entry = game_rva_named(CAN_USE_BREAK_IN_ITEM_RVA, "CAN_USE_BREAK_IN_ITEM_RVA").ok()?;
    // SAFETY: a one-argument predicate at an address this build mapped, called on the game thread
    // the engine already calls it from. It reads three fields and calls two further predicates; it
    // writes nothing and cannot re-enter `CanUseGoods`.
    let f = unsafe { core::mem::transmute::<usize, CanUseBreakInItemFn>(entry) };
    Some(unsafe { f(player) })
}

/// Host-side stub: there is no engine to ask.
#[cfg(not(windows))]
fn can_use_break_in_item(_player: usize) -> Option<bool> {
    None
}

/// Whether the player's own world currently holds other real players. `None` when either address
/// cannot be mapped or `GetPartyMemberInfo` returns null.
#[cfg(windows)]
fn world_has_other_players() -> Option<bool> {
    let get_info = game_rva_named(GET_PARTY_MEMBER_INFO_RVA, "GET_PARTY_MEMBER_INFO_RVA").ok()?;
    let has_phantoms = game_rva_named(
        PARTY_HAS_NON_NPC_PHANTOMS_RVA,
        "PARTY_HAS_NON_NPC_PHANTOMS_RVA",
    )
    .ok()?;
    // SAFETY: a nullary getter at an address this build mapped, on the game thread the engine
    // calls it from. It reads one field of a singleton and writes nothing.
    let info = unsafe { core::mem::transmute::<usize, GetPartyMemberInfoFn>(get_info)() };
    if info == 0 {
        return None;
    }
    // SAFETY: a one-argument predicate over the pointer the getter just returned. It builds a
    // stack `SummoningFrame`, reads it, destroys it, and writes nothing the caller owns.
    Some(unsafe { core::mem::transmute::<usize, HasNonNpcPhantomsFn>(has_phantoms)(info) })
}

/// Host-side stub: there is no party to count.
#[cfg(not(windows))]
fn world_has_other_players() -> Option<bool> {
    None
}

/// `CanUseGoods(goodsId, PlayerIns*, SpecialEffect*, CharacterType, rightWeaponId, leftWeaponId,
/// cannotConsumeForRepair)`.
///
/// # Safety
///
/// Game thread, called by the engine. Forwards all seven arguments to whatever `ORIG_CAN_USE_GOODS`
/// holds, which may be the next handler in the union chain rather than the game trampoline, so it
/// is called through [`er_hook::UnionFn7`] and not the game's own signature.
#[cfg(windows)]
unsafe extern "system" fn can_use_goods_hook(
    goods_id: usize,
    player: usize,
    special_effect: usize,
    chr_type: usize,
    right_weapon: usize,
    left_weapon: usize,
    cannot_consume_for_repair: usize,
) -> usize {
    let orig = ORIG_CAN_USE_GOODS.load(Ordering::Acquire);
    if orig == 0 {
        return 0;
    }
    // SAFETY: the slot holds either the game trampoline or the next handler, both `UnionFn7`.
    let original = unsafe { core::mem::transmute::<usize, er_hook::UnionFn7>(orig) };
    // SAFETY: forwarding the engine's own arguments, unaltered.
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

    if verdict != 0 || !is_invasion_finger(goods_id) {
        return verdict;
    }
    if connected_as_client() == Some(true) {
        LEFT_REFUSED_WHILE_CONNECTED.fetch_add(1, Ordering::Relaxed);
        return verdict;
    }
    // The return value hides which term refused, so the terms that must keep refusing are asked
    // directly; an unreadable answer forces. Frida on run `br-20260917-190536-c9d4`, solo, five
    // samples:
    //
    // ```text
    // canUseBreakInItem: true   canStartMultiplay: true   hasNonNpcPhantoms: false
    // ```
    //
    // So the refusing term is `IsInOnlineMode`, which this repo keeps false on purpose.
    if can_use_break_in_item(player) == Some(false) {
        LEFT_REFUSED_BY_BREAK_IN_TERM.fetch_add(1, Ordering::Relaxed);
        return verdict;
    }
    // A world with a co-op partner in it is not one to invade out of (unreadable forces).
    if world_has_other_players() == Some(true) {
        LEFT_REFUSED_WHILE_HOSTING.fetch_add(1, Ordering::Relaxed);
        return verdict;
    }
    // The first opened finger logs its region once (`1400011` permits invading, `1400000` does
    // not); `CanUseGoods` runs a few hundred times a second with a menu up.
    if FORCED.fetch_add(1, Ordering::Relaxed) == 0 {
        let region = play_region_id(player);
        crate::standalone_log(format_args!(
            "vanilla-fingers: opened goods {goods_id} in play region {region:?}. \
             CanUseBreakInItem was asked and allowed it: its region term is answered upstream by \
             the break-in region gate, so the engine gives the same answer to the running invasion \
             and the region pool as it gives this item. IsInSafePosRange and the 0x1a2 state-info \
             term can still refuse."
        ));
    }
    1
}

/// `player->playRegionId`, for the log line above. `None` when it cannot be read.
#[cfg(windows)]
fn play_region_id(player: usize) -> Option<u32> {
    if player == 0 {
        return None;
    }
    // SAFETY: fault-tolerant read of one int inside the `PlayerIns` the engine passed in.
    unsafe { er_game_base::mem::safe_read_i32(player + PLAYER_INS_PLAY_REGION_ID_OFFSET) }
        .map(|value| value as u32)
}

/// Install the gate override, once. Returns whether the hook is in place; a refusal is logged and
/// leaves the fingers greyed.
///
/// # Safety
///
/// Game task thread. Installs one native detour through the shared union.
#[cfg(windows)]
pub unsafe fn install() -> bool {
    static INSTALLED: AtomicUsize = AtomicUsize::new(0);
    if INSTALLED.load(Ordering::SeqCst) != 0 {
        return true;
    }

    // `register_union_hook7_runtime_derived` checks only `.pdata`, not the build, so
    // `game_rva_named` refuses this 2.7.2.0 rva on any other build.
    let Ok(entry) = game_rva_named(CAN_USE_GOODS_RVA, "CAN_USE_GOODS_RVA") else {
        crate::standalone_log(format_args!(
            "vanilla-fingers: CanUseGoods was measured on 2.7.2.0, not on {} -- the fingers stay \
             greyed",
            er_game_base::game_build::describe_build()
        ));
        return false;
    };
    // SAFETY: a seven-argument handler on a seven-argument target; `ORIG_CAN_USE_GOODS` is the
    // static the handler calls through `UnionFn7`.
    match unsafe {
        er_hook::register_union_hook7_runtime_derived(
            entry,
            can_use_goods_hook as er_hook::UnionFn7,
            &ORIG_CAN_USE_GOODS,
        )
    } {
        Ok(()) => {
            INSTALLED.store(1, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "vanilla-fingers: CanUseGoods @0x{entry:x} answered, no param byte written -- the \
                 three invasion fingers are usable and lobby_key is untouched"
            ));
            true
        }
        Err(status) => {
            crate::standalone_log(format_args!(
                "vanilla-fingers: CanUseGoods @0x{entry:x} refused: {status:?} -- the fingers stay \
                 greyed"
            ));
            false
        }
    }
}

/// `(forced, left refused while connected)`, for telemetry and tests.
#[must_use]
pub fn counters() -> (usize, usize) {
    (
        FORCED.load(Ordering::Relaxed),
        LEFT_REFUSED_WHILE_CONNECTED.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_three_invasion_fingers_are_opened() {
        assert!(is_invasion_finger(BLOODY_FINGER));
        assert!(is_invasion_finger(FESTERING_BLOODY_FINGER));
        assert!(is_invasion_finger(RECUSANT_FINGER));
        // The decompile's branch is `uVar31 == 0x66 || uVar31 - 0x6f < 2`, so 0x66, 0x6f and 0x70
        // and nothing adjacent.
        for neighbour in [101usize, 103, 110, 113, 0, 1] {
            assert!(
                !is_invasion_finger(neighbour),
                "{neighbour} is not a finger"
            );
        }
    }

    #[test]
    fn the_row_ids_are_the_decompiles_own_literals() {
        assert_eq!(BLOODY_FINGER, 0x66);
        assert_eq!(FESTERING_BLOODY_FINGER, 0x6f);
        assert_eq!(RECUSANT_FINGER, 0x70);
    }

    /// No write to the param table, which would move `lobby_key`.
    #[test]
    fn this_module_writes_no_param_byte() {
        let source = include_str!("can_use_goods_gate.rs");
        // Comments are stripped first, since the prose names `disable_offline`.
        let code: String = source
            .split("mod tests {")
            .next()
            .expect("a tests module")
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let body = code.as_str();
        for forbidden in [
            "write_volatile",
            "write_unaligned",
            "as *mut u8",
            "disable_offline",
        ] {
            assert!(
                !body.contains(forbidden),
                "`{forbidden}` in the gate module -- this module answers the predicate and must \
                 never write a param row"
            );
        }
    }

    /// The region question is answered upstream, not reproduced here (a reproduction got the
    /// invasion cancelled, network message `2200200`).
    #[test]
    fn the_region_question_is_answered_upstream_not_reproduced_here() {
        let source = include_str!("can_use_goods_gate.rs");
        let code: String = source
            .split("mod tests {")
            .next()
            .expect("a tests module")
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(code.contains("can_use_break_in_item(player) == Some(false)"));
        for rebuilt in ["IsInSafePosRangeFn", "HasSpecialEffectWithStateInfoFn"] {
            assert!(
                !code.contains(rebuilt),
                "`{rebuilt}` is back -- this module is rebuilding a predicate the engine owns, and \
                 the region flag it skips is still refusing every other caller"
            );
        }
    }

    #[test]
    fn the_regate_is_client_and_nothing_weaker() {
        use er_invasion_warp_core::join_progress::lobby_state;
        let source = include_str!("can_use_goods_gate.rs");
        assert!(source.contains("connected_as_client() == Some(true)"));
        // A search sits in `Joining` or `None`, where the finger must stay pressable.
        assert_ne!(lobby_state::CLIENT, lobby_state::JOINING);
        assert_ne!(lobby_state::CLIENT, lobby_state::NONE);
        assert_eq!(lobby_state::CLIENT, 6);
    }
}
