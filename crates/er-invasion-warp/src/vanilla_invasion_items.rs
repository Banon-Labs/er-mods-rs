//! The vanilla invasion fingers, re-enabled under Seamless and pointed at the local search.
//!
//! # Why they are greyed out
//!
//! `CanUseGoods` decides whether an inventory row's `Use` is available, and its return is one long
//! `and` -- any false term greys the row. One term reads this flag off the item's own param row:
//!
//! ```text
//! local_188 = IsInOnlineMode()      when paramRow->disable_offline != 0
//! ```
//!
//! Seamless runs its own netcode with the game's online flag clear, so that term drops. Measured
//! live: `CanUseBreakInItem` returns 1; the loaded rows are byte-identical to the installed
//! `regulation.bin` across all `0x60` bytes; and `IsInOnlineMode` is inlined into `CanUseGoods` on
//! 1.17 (hooking the 15-byte function caught zero calls).
//!
//! Clearing the bit is not done: the param write moves `lobby_key` and drops the player out of
//! every other Seamless player's matchmaking pool. The gate is answered in
//! [`crate::can_use_goods_gate`] instead; the row constants below serve the popup takeover.

/// `EquipParamGoods` row ids for the three fingers Seamless greys out.
#[cfg(windows)]
const BLOODY_FINGER_GOODS: u32 = 102;
#[cfg(windows)]
const FESTERING_BLOODY_FINGER_GOODS: u32 = 111;
#[cfg(windows)]
const RECUSANT_FINGER_GOODS: u32 = 112;

/// The category bits an inventory item id carries, from `goodsId & 0xfffffff | 0x40000000` as
/// `CanUseGoods` itself builds the key it looks up.
const ITEM_ID_CATEGORY: u32 = 0x4000_0000;

/// `_EQUIP_PARAM_GOODS_ST + 0x48` packs eight flags: `enable_live`, `enable_gray`, `enable_white`,
/// `enable_black`, `enable_multi`, `disable_offline`, `isEquip`, `isConsume`, in that order.
///
/// Below the paramdef drift at `0x4d`, so the offset holds on this build without re-measuring.
/// Read live on 1.17.1: rows 102 and 112 hold `0x63`, row 111 holds `0xe3`, bit 5 set in all three.
#[cfg(windows)]
const GOODS_FLAGS_OFFSET: usize = 0x48;
#[cfg(windows)]
const DISABLE_OFFLINE_BIT: u8 = 1 << 5;

/// `GoodsDialog.fmg` ids for the invasion-bounds popup and its two buttons (all three fingers raise
/// the same popup). From `item-msgbnd-dcx/GoodsDialog.fmg.xml`: 20000010 is `Attempting to invade
/// another world.\nSelect the bounds for the attempt.`, its neighbours the buttons. 20000011,
/// `Cancel invasion of other world?`, is the leave prompt and must never be treated as this one.
pub const INVASION_BOUNDS_PROMPT_MSG: u32 = 20_000_010;
/// `Nearby only`.
pub const NEARBY_ONLY_MSG: u32 = 20_000_015;
/// `Both near and far`.
pub const BOTH_NEAR_AND_FAR_MSG: u32 = 20_000_016;

/// The two choices the game's own invasion popup offers, in its own words. The only thing that
/// decides how far a search may reach (no config key may disagree with the button);
/// `prefilter_radius` says how wide near is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchRange {
    /// `Nearby Only (default)` -- a pool of places around the player that never widens.
    NearbyOnly,
    /// `Both near and far` -- the same pool first, then anywhere at all once it is exhausted.
    BothNearAndFar,
}

impl SearchRange {
    /// Which button this is, by its `GoodsDialog` message id.
    #[must_use]
    pub const fn from_message_id(message_id: u32) -> Option<Self> {
        match message_id {
            NEARBY_ONLY_MSG => Some(Self::NearbyOnly),
            BOTH_NEAR_AND_FAR_MSG => Some(Self::BothNearAndFar),
            _ => None,
        }
    }

    /// The configured radius and exhaustion behaviour this choice asks for. Neither button means one
    /// block; the rows differ only in whether the search may stop being near:
    ///
    /// | button | radius | when the ring is exhausted |
    /// | --- | --- | --- |
    /// | `Nearby only` | the player's configured radius | stop |
    /// | `Both near and far` | the same radius | drop the filter and search everywhere |
    ///
    /// The exact vanilla pool is `playRegionId` equality (`GLOBAL_FieldArea->playRegionParamId`, read
    /// by `CanUseGoods`; `isBreakInMultiRegion` widens past it). This crate filters by map tile, so
    /// the radius stands in for the region pool.
    #[must_use]
    pub const fn as_config(self, configured_radius: u8) -> (u8, bool) {
        match self {
            Self::NearbyOnly => (configured_radius, false),
            Self::BothNearAndFar => (configured_radius, true),
        }
    }
}

/// The inventory item id for a goods row.
#[must_use]
pub const fn with_category(goods_id: u32) -> u32 {
    (goods_id & 0x0fff_ffff) | ITEM_ID_CATEGORY
}

/// Whether this item is one whose popup this module routes (the range comes from the button, never
/// from which finger was used).
#[must_use]
pub fn routes_the_range_popup(item_id: u32) -> bool {
    item_id == with_category(102) || item_id == with_category(111) || item_id == with_category(112)
}

/// Clear `disable_offline` on the three fingers, once. Returns whether every row was found and left
/// with the bit clear; an early tick before the param tables exist retries.
///
/// # Safety
///
/// Game task thread. Writes one byte inside a row the engine's own lookup handed back.
#[cfg(windows)]
pub unsafe fn enable_offline_use() -> bool {
    use core::sync::atomic::{AtomicUsize, Ordering};

    static DONE: AtomicUsize = AtomicUsize::new(0);
    static REFUSAL_SAID: AtomicUsize = AtomicUsize::new(0);

    if DONE.load(Ordering::SeqCst) != 0 {
        return true;
    }
    let mut cleared = 0;
    for goods_id in [
        BLOODY_FINGER_GOODS,
        FESTERING_BLOODY_FINGER_GOODS,
        RECUSANT_FINGER_GOODS,
    ] {
        // SAFETY: game task thread; answers `None` rather than faulting before the tables exist.
        let Some(row) = (unsafe { crate::lynchpin_use::goods_row(goods_id) }) else {
            if REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "vanilla-fingers: goods row {goods_id} is not resolvable yet -- the param \
                     tables are not up. Retried every tick; printed once."
                ));
            }
            return false;
        };
        let field = row + GOODS_FLAGS_OFFSET;
        // SAFETY: fault-tolerant read of one byte inside a row the engine just handed back.
        let Some(before) = (unsafe { er_game_base::mem::safe_read_u8(field) }) else {
            return false;
        };
        if before & DISABLE_OFFLINE_BIT == 0 {
            continue;
        }
        // SAFETY: same byte, inside the same row.
        unsafe { core::ptr::write_volatile(field as *mut u8, before & !DISABLE_OFFLINE_BIT) };
        cleared += 1;
        crate::standalone_log(format_args!(
            "vanilla-fingers: goods {goods_id} row 0x{row:x}+0x48 {before:#04x} -> {:#04x}",
            before & !DISABLE_OFFLINE_BIT
        ));
    }
    DONE.store(1, Ordering::SeqCst);
    crate::standalone_log(format_args!(
        "vanilla-fingers: {cleared} row(s) re-enabled -- CanUseGoods requires IsInOnlineMode when \
         disable_offline is set, and Seamless keeps the game's own online flag clear."
    ));
    true
}

/// Queue every place this search will ask about, so [`search_banner`] can name them one a second on
/// the game task. Not driven from the query detour: Seamless does not issue `RequestLobbyList`
/// (six runs, `SetLobbyData` through the same interface as control). An unreadable block clears the
/// queue rather than reciting a stale ring.
#[cfg(windows)]
fn queue_the_places_being_searched() {
    use crate::local_invasion_filter::search_banner;

    let radius = crate::local_invasion_filter::current_config_snapshot()
        .map_or(1, |config| config.prefilter_radius);
    let Ok(base) = er_game_base::mem::game_module_base() else {
        search_banner::clear();
        return;
    };
    // SAFETY: game task thread, called from the bounds popup's own answer handler; the getter is
    // address-checked for this build and writes only the local it is given.
    let Some(block) = (unsafe { er_invasion_warp_core::warp::current_block_id(base) }) else {
        search_banner::clear();
        crate::standalone_log(format_args!(
            "vanilla-fingers: the block the player is standing in is not readable, so the search \
             banner has no places to name. The search itself is unaffected."
        ));
        return;
    };
    let ring = search_banner::nearby_ring(block, radius);
    // `Nearby only` never skips the ring (as in `hunt_target`'s `NobodyPublishes` branch): the ring
    // is its whole search, so every place is queued, recited and asked, cycling while armed.
    if crate::local_invasion_filter::finger_reach_is_nearby_only() {
        search_banner::queue_ring(&ring, true);
        crate::lobby_preflight::arm_sweep(&ring);
        crate::standalone_log(format_args!(
            "vanilla-fingers: queued all {} nearby place(s) around block 0x{block:08x} at radius \
             {radius} even though the pre-flight found no host anywhere carrying a block id. \
             `Nearby only` does not take the skip: the ring is what that row searches, not a \
             prelude to something wider, so every place is named and asked and the rotation keeps \
             cycling them.",
            ring.len()
        ));
        return;
    }
    if crate::lobby_preflight::verdict() == crate::lobby_preflight::Verdict::NobodyPublishes {
        // An empty ring makes `nearby` report `Empty(0)`, so `Both near and far` widens on this
        // frame rather than after 49 round-trips at 138ms each (run br-20260917-155917-7c3a).
        // `Unknown` does not take this branch. Nothing is recited.
        crate::lobby_preflight::arm_sweep(&[]);
        search_banner::clear();
        crate::local_invasion_filter::banner::announce_nothing_to_search(
            true,
            crate::local_invasion_filter::finger_reach_is_nearby_only(),
        );
        crate::standalone_log(format_args!(
            "vanilla-fingers: skipped all {} nearby place(s) around block 0x{block:08x} at radius \
             {radius} -- the pre-flight already found no host anywhere carrying a block id, so \
             every one of those queries is known empty. The nearby half is over on this frame, the \
             place queue is left empty rather than recited, and the search widens now.",
            ring.len()
        ));
        return;
    }
    search_banner::queue_ring(
        &ring,
        crate::local_invasion_filter::finger_reach_is_nearby_only(),
    );
    // The same list, asked about: the sweep makes the banner true and ends the near half of
    // `Both near and far`.
    crate::lobby_preflight::arm_sweep(&ring);
    crate::standalone_log(format_args!(
        "vanilla-fingers: queued {} place(s) for the search banner around \
         block 0x{block:08x} at radius {radius}, named one per \
         {}ms on the game task, and armed a lobby query for each of them",
        search_banner::pending(),
        search_banner::STEP_INTERVAL_MS
    ));
}

/// Host-side stub: there is no player standing anywhere and no banner to paint.
#[cfg(not(windows))]
fn queue_the_places_being_searched() {}

/// Put the range the player chose in force for this search, as an in-memory override that
/// [`crate::local_invasion_filter::current_config`] overlays on the loaded config (never written
/// to it). It forces `enabled`, `hunt` and `steam_hooks` for the search's lifetime.
/// `_remembered_radius` is unused; the radius reaches the search through the overlay.
#[cfg(windows)]
pub fn adopt_search_range(range: SearchRange, _remembered_radius: u8) -> bool {
    use crate::local_invasion_filter::{FINGER_REACH_NEAR_AND_FAR, FINGER_REACH_NEARBY};

    let reach = match range {
        SearchRange::NearbyOnly => FINGER_REACH_NEARBY,
        SearchRange::BothNearAndFar => FINGER_REACH_NEAR_AND_FAR,
    };
    crate::local_invasion_filter::set_finger_reach(reach);
    crate::standalone_log(format_args!(
        "vanilla-fingers: {range:?} is in force for this search as an in-memory override -- the \
         player's er-invasion-warp.toml is not read for it and not written to."
    ));
    true
}

/// `CS::CSPlayerMenuCtrl` -- the vanilla invasion start, shared by all three fingers.
///
/// The ctrl's step machine dispatches on `+0x10`: 1 raises the bounds popup, 2 handles the answer,
/// 5 tears down. The step-2 handler reads the pressed row once and switches on `opmeMenuType`, and
/// all three fingers converge here when no search is already running.
///
/// 2.7.2.0 `0x1407c3100` (1.16.2 `0x1407c1dd0`), paired across builds by a masked signature, so
/// `verify_seam`'s prologue check is the gate.
#[cfg(windows)]
const START_VANILLA_INVASION: crate::map_seams::MapSeam = crate::map_seams::MapSeam {
    name: "CS::CSPlayerMenuCtrl::StartInvasionFromBoundsPopup",
    rva: 0x007c_3100,
    prologue: &[0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x20],
    arg_count: 3,
};

/// The trampoline, once the detour is in.
#[cfg(windows)]
static ORIG_START_INVASION: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

/// `CS::CSPlayerMenuCtrl::ConfirmCancelInvasionSearch` -- the yes/no a finger raises once a
/// search of its own is already running. The step machine (1.16.2 `0x1407c24f0`) asks the game's
/// own `BreakInManager` before it routes a finger's press:
///
/// ```text
///   case INVADE_BLOODY_FINGER:   active = IsSearchActive_RedInvasionA(netMan->breakInManager);
///   case INVADE_WORLD_RECUSANT:  active = IsSearchActive_RedIvasionB(...);
///   case INVADE_WORLD_FESTERING: active = IsSearchActive_RedInvasionALimited(...);
///     if (!active) { StartInvasionFromBoundsPopup(ctrl, ..); return; }   // 2.7.2.0 0x1407c3100
///     ConfirmCancelInvasionSearch(ctrl, ..);                             // 2.7.2.0 0x1407c32c0
/// ```
///
/// So a finger's second press lands here, on `GoodsDialog` 20000011 `Cancel invasion of other
/// world?`, and our search must be stood down with vanilla's.
///
/// The two functions share their opening `0x46` bytes in every build, so the prologue is only a
/// drift check. [`the_cancel_seam_is_not_its_twin`] uses the one sequence they do not share:
/// `c6 43 3d` (`mov byte [rbx+0x3d], imm8`, the `isBreakInMultiRegion` write) at `+0x87` and
/// `+0xa7` of the start handler and nowhere in this one, in 1.16.2, 1.17.1 and 2.7.2.0 alike.
/// 2.7.2.0 `0x1407c32c0` (1.16.2 `0x1407c1f90`).
#[cfg(windows)]
const CANCEL_VANILLA_INVASION: crate::map_seams::MapSeam = crate::map_seams::MapSeam {
    name: "CS::CSPlayerMenuCtrl::ConfirmCancelInvasionSearch",
    rva: 0x007c_32c0,
    prologue: &[0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x20],
    arg_count: 3,
};

/// The trampoline for [`CANCEL_VANILLA_INVASION`], once its detour is in.
#[cfg(windows)]
static ORIG_CANCEL_INVASION: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

/// `mov byte [rbx+0x3d], imm8` -- the `isBreakInMultiRegion` write, present only in the twin.
#[cfg(windows)]
// AOB signature: opcode and modrm of `mov byte [rbx+0x3d], imm8` with the immediate left off,
// hunted at an unknown offset inside a resolved function body, so it matches both stores
// whatever each writes.
const IS_BREAK_IN_MULTI_REGION_WRITE: [u8; 3] = [0xc6, 0x43, 0x3d];

/// How far into the resolved function the twin test reads: this seam's own `.pdata` extent
/// (`PDATA:0xae/0xae`; the twin's is `0xd2`, its first write at `+0x87` in `eldenring-deobf.bin`
/// and the 1.17, 1.17.1 and 1.17.2 images alike).
#[cfg(windows)]
const TWIN_TEST_WINDOW: usize = 0xae;

/// A range to answer the bounds popup with, regardless of the row pressed. Zero is the resting
/// value and means the player's own press decides.
#[cfg(windows)]
pub(crate) static FORCED_SEARCH_RANGE: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
#[cfg(windows)]
pub(crate) const FORCED_RANGE_NONE: usize = 0;
#[cfg(windows)]
pub(crate) const FORCED_RANGE_NEARBY: usize = 1;
#[cfg(windows)]
pub(crate) const FORCED_RANGE_NEAR_AND_FAR: usize = 2;

/// `CSPlayerMenuCtrl + 0x3d` -- `isBreakInMultiRegion`, where vanilla records the pressed row.
///
/// Cross-checked against a live dump: `+0x8` `selectedGoodsItemId` held `0x40000070` while the
/// Recusant Finger's popup was up, and `+0x10` stepped `0 -> 1 -> 2 -> 3 -> 0` across one use.
#[cfg(windows)]
const CTRL_IS_BREAK_IN_MULTI_REGION: usize = 0x3d;
/// `CSPlayerMenuCtrl + 0x8` -- `selectedGoodsItemId`, the item whose popup this is; the step alone
/// cannot identify a finger's range dialog.
#[cfg(windows)]
const CTRL_SELECTED_GOODS: usize = 0x8;
/// The ctrl's step, and the two values that mean a row was actually pressed.
#[cfg(windows)]
const CTRL_STEP_OFFSET: usize = 0x10;
#[cfg(windows)]
const CTRL_STEP_CHOSE_ROW: [i32; 2] = [3, 4];
/// The step the ctrl holds while the bounds popup is on screen with no row pressed (Frida on this
/// handler, run `br-20260918-041114-10d1`: `step=2` at every 900-call heartbeat).
#[cfg(windows)]
const CTRL_STEP_BOUNDS_POPUP_OPEN: i32 = 2;
/// `CSMenuManImp + 0x90` -- `field99_0x90`, the shown-menu-window flags, one byte per window (not a
/// keystate array). Ghidra's curated `CSMenuManImp` declares it `byte[70]` between `windowJob` at
/// `+0x88` and the next field at `+0xd6`; both readers index it by a window index resolved from a
/// menu kind (2.7.2.0 addresses; 1.16.2 `0x1407664f0` / `FUN_140767df0`, 1.17.0 `FUN_1407c3210` /
/// `FUN_140768c70`):
///
/// ```text
///   getShownMenuFlags 0x140767820:  idx = FUN_140769120(scratch, kind); if (idx < 0x47)
///                                   flags |= ... (field99_0x90[idx] & 1)
///   FUN_1407c36c0:                  idx = FUN_140769120(scratch, 2 / 0x1c / 0x1f / 0x20);
///                                   ... (field99_0x90[idx] & 3) == 3
/// ```
///
/// Every read tests `& 1` or `& 3`, bounded by the array's length.
#[cfg(windows)]
const SHOWN_MENU_WINDOW_FLAGS_OFFSET: usize = 0x90;
/// How many windows that array holds -- `byte[70]` in the curated `CSMenuManImp`, `< 0x47` in the
/// game's own bounds checks.
#[cfg(windows)]
const SHOWN_MENU_WINDOW_COUNT: usize = 0x46;
/// The last window census reported, so a change is one line and a quiet frame is none.
#[cfg(windows)]
static SHOWN_MENU_WINDOWS_SAID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// `GLOBAL_CSPcKeyConfig` -- the singleton holding what the player has each action bound to. On
/// 1.17 `FUN_140756e50` loads `qword ptr [0x143d61f08]`, null-checks it against the
/// `FD4Singleton` assert, and passes it to [the action lookup](`KEY_CONFIG_ACTION_TABLE_OFFSET`);
/// on 2.7.2.0 the global is `0x143d64f28`. The shared constant: run `br-20260919-053046-86c0`
/// (`scripts/frida/keyconfig-two-spellings-agree.js`) read the same `0x3ec4680` through both
/// spellings, and one name with two values escaped `scripts/audit-1170-readiness.py`.
#[cfg(windows)]
const CS_PC_KEY_CONFIG_GLOBAL_RVA: usize = er_game_base::rva::CS_PC_KEY_CONFIG_SINGLETON_RVA;
/// Where the rebindable-action table starts inside `CSPcKeyConfig`, and how a row is addressed.
///
/// `FUN_140242ab0(cfg, out, action, deviceKind)` is the whole definition:
///
/// ```text
///   if (action < 0x36) { row = cfg + action * 0x14 + 0x440; FUN_140242b00(row, out, kind); }
///   else                 FUN_140242a90(out);            // unbound
/// ```
#[cfg(windows)]
const KEY_CONFIG_ACTION_TABLE_OFFSET: usize = 0x440;
#[cfg(windows)]
const KEY_CONFIG_ACTION_STRIDE: usize = 0x14;
/// The action row the game's menu back-out lives in, identified from the table's contents (the
/// 1.17 dump names nothing here). `FUN_140242b00` splits a row by device: kind 0 reads word 0,
/// kind 1 words 1-2, kind 2 words 3-4; word 3 of rows `0x2c`/`0x2d` is `9`/`10`, what
/// `FUN_140756e50` compares its kind-2 answer against, so word 0 is the pad button and word 1 the
/// keyboard key.
///
/// Word 1 is a DirectInput scancode biased by [`KEYBOARD_CODE_DIK_BIAS`]: rows `0x01`-`0x04` hold
/// `0x11`/`0x1f`/`0x1e`/`0x20` (`W`/`S`/`A`/`D`), row `0x18` `0x01` (`Escape`), row `0x34` `0x1c`
/// (`Enter`), row `0x35` `0x0e` (`Backspace`). Row `0x25` decodes to `Q` and `0x22` to `E`, the pair
/// the menu-input queries ask about together (`FUN_14075dd40` takes `0x22`, `FUN_14075dcc0`
/// `0x25`). `USER-STATED` 2026-09-18: Q backs out of a menu.
#[cfg(windows)]
const MENU_BACK_ACTION: usize = 0x25;
/// Word 0 of a row: the pad button code, in the game's own `2000`..`2013` numbering.
#[cfg(windows)]
const KEY_CONFIG_PAD_CODE_OFFSET: usize = 0x0;
/// Word 1 of a row: the keyboard key.
#[cfg(windows)]
const KEY_CONFIG_KEYBOARD_CODE_OFFSET: usize = 0x4;
/// What word 1 adds to a DirectInput scancode. See [`MENU_BACK_ACTION`] for the seven rows that
/// pin it.
#[cfg(windows)]
const KEYBOARD_CODE_DIK_BIAS: i32 = 0x45;
/// What the game writes into a row's word for a device the action is not bound on.
#[cfg(windows)]
const KEY_CONFIG_UNBOUND: i32 = -1;
/// Bit `0x80` of a DirectInput scancode means the `0xe0`-prefixed key of that number.
#[cfg(windows)]
const DIK_EXTENDED_BIT: u32 = 0x80;
/// The `0xe0` prefix spelled the way `MapVirtualKeyW` wants a scancode carrying one.
#[cfg(windows)]
const SCANCODE_EXTENDED_PREFIX: u32 = 0xe000;
/// `MAPVK_VSC_TO_VK_EX` -- scancode to virtual key, keeping left and right apart.
#[cfg(windows)]
const MAPVK_VSC_TO_VK_EX: u32 = 3;

/// What the player's key config currently binds the menu back-out to: `(pad code, keyboard key)`.
#[cfg(windows)]
fn menu_back_binding() -> Option<(i32, i32)> {
    let base = er_game_base::mem::game_module_base().ok()?;
    let config = er_game_base::mem::read_global_ptr(
        base,
        CS_PC_KEY_CONFIG_GLOBAL_RVA,
        "GLOBAL_CSPcKeyConfig",
    );
    if config == 0 {
        return None;
    }
    let row = config.checked_add(
        KEY_CONFIG_ACTION_TABLE_OFFSET + MENU_BACK_ACTION * KEY_CONFIG_ACTION_STRIDE,
    )?;
    // SAFETY: both reads are bounds-checked `safe_read_i32`, at a row the game's own lookup
    // addresses the same way, in a singleton that has just been null-checked.
    let pad = unsafe { er_game_base::mem::safe_read_i32(row + KEY_CONFIG_PAD_CODE_OFFSET) }?;
    let key = unsafe { er_game_base::mem::safe_read_i32(row + KEY_CONFIG_KEYBOARD_CODE_OFFSET) }?;
    Some((pad, key))
}

/// Turn a key-config keyboard word into the virtual key `GetAsyncKeyState` answers for, through the
/// active layout (`MapVirtualKeyW`), so a physical `Q` on azerty resolves to `A`.
#[cfg(windows)]
fn virtual_key_for(keyboard_code: i32) -> Option<i32> {
    let scancode = u32::try_from(keyboard_code.checked_sub(KEYBOARD_CODE_DIK_BIAS)?).ok()?;
    if scancode == 0 || scancode > u32::from(u8::MAX) {
        return None;
    }
    let scancode = if scancode & DIK_EXTENDED_BIT == 0 {
        scancode
    } else {
        SCANCODE_EXTENDED_PREFIX | (scancode & !DIK_EXTENDED_BIT)
    };
    // SAFETY: a `user32` call taking two integers and returning one, with no pointer anywhere.
    let virtual_key = unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK_EX) };
    i32::try_from(virtual_key).ok().filter(|key| *key != 0)
}

/// The key this player backs out of menus with, read every poll from the same
/// [`CS_PC_KEY_CONFIG_GLOBAL_RVA`] row the game's menu-input layer reads, so a rebind takes effect
/// at once. The fallback (`Q`, this build's default) covers a frame where the singleton is not up
/// or the row reads unbound.
#[cfg(windows)]
fn cancel_key_in_force() -> i32 {
    menu_back_binding()
        .filter(|(_, key)| *key != KEY_CONFIG_UNBOUND)
        .and_then(|(_, key)| virtual_key_for(key))
        .unwrap_or(er_invasion_warp_core::keybind::VK_Q)
}
/// `XINPUT_GAMEPAD_B` -- the pad half, and not a guess at all: `B` is the game's own cancel.
#[cfg(windows)]
const XINPUT_GAMEPAD_B: u16 = 0x2000;
/// The pad slot read.
#[cfg(windows)]
const XINPUT_PLAYER_SLOT: u32 = 0;
/// `XINPUT_STATE` is `DWORD dwPacketNumber` then `XINPUT_GAMEPAD`, whose first field is
/// `WORD wButtons`, so the buttons sit at `+4` and the whole struct is 16 bytes.
#[cfg(windows)]
const XINPUT_STATE_SIZE: usize = 16;
#[cfg(windows)]
const XINPUT_BUTTONS_OFFSET: usize = 4;
/// Bit 15 of a `GetAsyncKeyState` answer: down right now. Bit 0 is never read: it is consumed by
/// whoever reads it, and `local_invasion_filter::hotkeys` watches it on its own keys.
#[cfg(windows)]
const KEY_DOWN_MASK: i16 = -0x8000;
/// How far the cancel census sweeps. The Win32 virtual-key space is `0x01`..=`0xfe`.
#[cfg(windows)]
const VK_CENSUS_MAX: i32 = 0xfe;
/// Whether the cancel input was already down on the previous frame, so a press is an edge (the
/// handler runs every frame the dialog is up).
#[cfg(windows)]
static CANCEL_WAS_DOWN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Whether the cancel input has been seen released since this popup opened, so the press that
/// opened the dialog cannot close it on its first frame.
#[cfg(windows)]
static CANCEL_RELEASED_SINCE_OPEN: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
/// The last cancel-census line, so a press is one line and a quiet frame is none.
#[cfg(windows)]
static PRESSED_INPUTS_SAID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
#[cfg(windows)]
const MULTI_REGION_OFF: u8 = 0;
/// Said once when a popup that is not a finger's reaches the takeover.
#[cfg(windows)]
static UNROUTED_POPUP_SAID: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

impl SearchRange {
    /// Which row vanilla recorded, read back from its own field.
    #[cfg(windows)]
    #[must_use]
    fn from_multi_region_flag(flag: u8) -> Self {
        if flag == MULTI_REGION_OFF {
            Self::NearbyOnly
        } else {
            Self::BothNearAndFar
        }
    }
}

/// Let vanilla record the choice, then put the mod's search in force with the range it chose. The
/// original runs first: it reads the pressed row, writes `isBreakInMultiRegion` and advances the
/// menu's own step machine. `cancelled` is the popup's cancel flag and passes straight through.
///
/// # Safety
///
/// Called by MinHook in place of the game's function, on the game's own menu thread.
#[cfg(windows)]
unsafe extern "system" fn start_invasion_entry(
    ctrl: usize,
    cancelled: usize,
    popup: usize,
    spare: usize,
) -> usize {
    use core::sync::atomic::Ordering;

    let orig = ORIG_START_INVASION.load(Ordering::SeqCst);
    if orig == 0 {
        return 0;
    }
    // The back-out is decided ahead of the original, because it is an argument to it (see
    // [`player_backed_out`]).
    //
    // SAFETY: one dword inside the ctrl this handler was called with, fault-closed.
    let popup_is_up = unsafe { er_game_base::mem::safe_read_i32(ctrl + CTRL_STEP_OFFSET) }
        == Some(CTRL_STEP_BOUNDS_POPUP_OPEN);
    let backing_out = popup_is_up && cancelled & 0xff == 0 && {
        report_shown_menu_windows(cancelled);
        report_pressed_cancel_inputs();
        player_backed_out()
    };
    let cancelled = if backing_out { 1 } else { cancelled };
    // SAFETY: the trampoline stored for this exact target, called with its own arguments.
    let answer = unsafe {
        core::mem::transmute::<usize, er_hook::UnionFn>(orig)(ctrl, cancelled, popup, spare)
    };
    if backing_out {
        crate::standalone_log(format_args!(
            "vanilla-fingers: you cancelled at the invasion-bounds popup, so the game's own \
             back-out arm ran -- this handler was given cancelled=1 and it answered {answer}, the \
             same call and the same answer vanilla makes when its own press term fires. That term \
             cannot fire here: it looks up menu entry id 0xf and no menu owner in the process \
             carries one, measured on run br-20260918-051844-3aec."
        ));
        return answer;
    }
    if cancelled & 0xff != 0 {
        return answer;
    }
    // Act only on the frame a row was pressed, read from the step: the original answers 1 even
    // with no row picked (run `br-20260916-005322-27ca`: 216 adoptions, 214 of them idle frames).
    // Only the two selection arms advance the step, to `(selectedGoodsItemId == -1) + 3`.
    // SAFETY: one dword inside the object the game just finished writing, fault-closed.
    let Some(step) = (unsafe { er_game_base::mem::safe_read_i32(ctrl + CTRL_STEP_OFFSET) }) else {
        return answer;
    };
    // The popup is up and nobody has pressed a row.
    //
    // The `dl` this detour receives as `cancelled` (1.17.0 names; 2.7.2.0: tick `0x1407c2f90`,
    // `FUN_1407c3210` = `0x1407c36c0`, `FUN_140660f70` = `0x140661420`, `FUN_1404fa370` =
    // `0x1404fa450`): the ctrl tick `FUN_1407c2ae0(ctrl, param_2)` at step 2 calls
    // `FUN_1407c3210(ctrl, param_2)`, whose whole body is
    //
    // ```text
    //   return backOut | shownWindowKind2 | shownWindowKind1c | (shownKind1f && shownKind20);
    // ```
    //
    // `backOut` is `param_2`, which is `A || B` from `FUN_140660f70`: `A = owner[0x1c5] >> 1 & 1`,
    // `B = FUN_1404fa370(owner + 0x178, 0xf)`, a pending-event lookup walking the list at
    // `source + 0x8` for a child whose `+0x156` is the event id (fed through the switch arm at case
    // `0x15`/`0x16`, from `0x14066161b`).
    //
    // Measured on run `br-20260918-051844-3aec` (Frida on predicate B, ~2,000 frames, this ctrl's
    // owner matched by `owner + 0x6a0`): the flag byte read `0x8` every frame (`A` clear), and
    // across all 55 menu owners the entry ids present are
    //
    // ```text
    //   0x0 0x8 0x47 0x78 0x8f 0x93 0x10b 0x116 0x130 0x131
    //   0x143 0x187 0x18f 0x19c 0x19d 0x1a3 0x1a4 0x1a9 0x1fb
    // ```
    //
    // with no `0xf`, so vanilla's back-out cannot fire. This mod put the dialog up
    // (`crate::can_use_goods_gate`), so [`player_backed_out`] supplies it. `CSMenuMan + 0x90 + 0x2b`
    // bit 2 is a window flag the menu system raises itself, not a Back key (run
    // `br-20260918-050115-c1ba`).
    if step == CTRL_STEP_BOUNDS_POPUP_OPEN {
        return answer;
    }
    // Not showing the popup: the next one needs its own release before a press counts.
    #[cfg(windows)]
    CANCEL_RELEASED_SINCE_OPEN.store(false, core::sync::atomic::Ordering::SeqCst);
    if !CTRL_STEP_CHOSE_ROW.contains(&step) {
        return answer;
    }
    // SAFETY: one byte inside the same object, fault-closed.
    let Some(flag) =
        (unsafe { er_game_base::mem::safe_read_u8(ctrl + CTRL_IS_BREAK_IN_MULTI_REGION) })
    else {
        return answer;
    };
    // Which item raised this popup: the step and `isBreakInMultiRegion` (0 at rest) cannot
    // identify it (run br-20260917-224016-b8a1 adopted a popup no finger raised and drove an
    // invasion). A goods id `0x40000000 | row` is not produced by accident.
    let selected = unsafe { er_game_base::mem::safe_read_i32(ctrl + CTRL_SELECTED_GOODS) }
        .map(|item| item as u32);
    let Some(selected) = selected.filter(|item| routes_the_range_popup(*item)) else {
        if !UNROUTED_POPUP_SAID.swap(true, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "vanilla-fingers: the bounds popup reached step={step} with selectedGoodsItemId={:?},                  which is not one of the three invasion fingers -- declining it. This module drives                  Seamless's invade action, so adopting a popup nobody raised with a finger starts an                  invasion the player never asked for. Printed once; the decline itself is every time.",
                selected.map(|item| format!("{item:#x}")),
            ));
        }
        return answer;
    };
    let chosen = SearchRange::from_multi_region_flag(flag);
    // A test override for the `Both near and far` branch: under agent input the popup answers row
    // 0 every time (br-20260916-083008-92e8 and after). Zero, the resting value, is inert.
    let forced = FORCED_SEARCH_RANGE.load(Ordering::SeqCst);
    let range = match forced {
        FORCED_RANGE_NEARBY => SearchRange::NearbyOnly,
        FORCED_RANGE_NEAR_AND_FAR => SearchRange::BothNearAndFar,
        _ => chosen,
    };
    if forced != FORCED_RANGE_NONE {
        crate::standalone_log(format_args!(
            "vanilla-fingers: the popup answered {chosen:?} and an override replaced it with              {range:?}. This is a test hook, not a product path -- the player's press is what              decides when nothing has set it."
        ));
    }
    let adopted = adopt_search_range(range, 0);
    // Never driven inline on this thread without a captured owner: the bounds popup is the game's
    // own menu with no `ersc` frame beneath it, so `ersc+0x25850` is a first acquire that blocked
    // the menu thread (2026-09-16, owner refused for `0x3b81506c3b8150c8` at `+0x58`). Arming
    // blocks a thread of ours instead.
    //
    // The pre-flight existence query is armed before the ring, so a `no` can turn the ring off
    // before its first query (Frida, run br-20260917-155917-7c3a).
    crate::lobby_preflight::arm();
    queue_the_places_being_searched();
    let requested = match range {
        // `Both near and far` drives Seamless's invade action through the captured option-menu
        // object and presses nothing. Measured 2026-09-16: a Frida session calling
        // `ersc+0x25850` with `show`'s object landed the player in another host's world (session
        // `0x1 -> 0xe -> 0xf -> 0x13 -> 0x14 -> 0x16`, invasion SpEffects set).
        // `drive_invade_with_owner` validates the owner (`+0x58` a session, idle, sane lock) first.
        SearchRange::BothNearAndFar => {
            match crate::local_invasion_filter::search_banner::captured_menu_object() {
                Some(owner) => crate::local_invasion_filter::drive_invade_with_owner(
                    owner,
                    "the vanilla finger's Both near and far",
                ),
                // No object this frame: arm, and the next tick that resolves an idle session starts
                // the search.
                None => crate::local_invasion_filter::arm_invade_request(
                    "a vanilla invasion finger, near and far, with no menu object captured yet",
                ),
            }
        }
        SearchRange::NearbyOnly => {
            crate::local_invasion_filter::arm_invade_request("a vanilla invasion finger")
        }
    };
    // A row that could not start a search must retire the override it adopted (only
    // `stand_down_hunt` clears it; left in force it judged the player's own Lynchpin matches, run
    // br-20260916-235321-0597).
    if !requested {
        crate::local_invasion_filter::stand_down_hunt(
            "the finger's search could not start, so its override is retired rather than left \
             armed with nothing running behind it",
        );
    }
    let driven = false;
    // Only claim a search that started.
    if requested {
        announce_search(range);
    } else {
        announce_search_refused();
    }
    crate::standalone_log(format_args!(
        "vanilla-fingers: the bounds popup chose {range:?} (isBreakInMultiRegion={flag}, \
         step={step}), adopted={adopted}, driven_inline={driven}, requested={requested}, \
         selectedGoodsItemId={selected:#x}"
    ));
    answer
}

/// Log which menu windows the front end has up while the bounds popup waits, on change only.
/// 2.7.2.0 `0x1407c36c0` (1.17.0 `FUN_1407c3210`), whose return arrives here as `cancelled`, ORs
/// the back-out with three shown-window tests, so this tells a window coming up from a press. It
/// is not a keystate census (see [`SHOWN_MENU_WINDOW_FLAGS_OFFSET`]).
///
/// # Safety
///
/// Game menu thread, and every read is fault-closed: an unresolved global or an unmapped page
/// yields `None` and the sample is skipped rather than faulting. It writes nothing.
#[cfg(windows)]
fn report_shown_menu_windows(cancelled: usize) {
    let Ok(module_base) = er_game_base::mem::game_module_base() else {
        return;
    };
    // SAFETY: fault-closed read of a data global whose address is build-checked.
    let Some(manager) = (unsafe {
        er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
            module_base,
            er_game_base::rva::CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        ))
    })
    .filter(|&pointer| pointer > 0x10000) else {
        return;
    };
    let mut shown: Vec<String> = Vec::new();
    for window in 0..SHOWN_MENU_WINDOW_COUNT {
        // SAFETY: one byte inside the manager's own shown-window array, fault-closed, and the walk
        // stops at the length Ghidra declares and the game's own bounds checks use.
        let Some(flags) = (unsafe {
            er_game_base::mem::safe_read_u8(manager + SHOWN_MENU_WINDOW_FLAGS_OFFSET + window)
        }) else {
            return;
        };
        if flags != 0 {
            shown.push(format!("{window:#04x}={flags:#04x}"));
        }
    }
    let now = if shown.is_empty() {
        format!("dl={cancelled:#x} windows=none")
    } else {
        format!("dl={cancelled:#x} windows={}", shown.join(","))
    };
    let Ok(mut said) = SHOWN_MENU_WINDOWS_SAID.lock() else {
        return;
    };
    if said.as_deref() == Some(now.as_str()) {
        return;
    }
    let before = said.clone().unwrap_or_else(|| "nothing yet".to_owned());
    *said = Some(now.clone());
    crate::standalone_log(format_args!(
        "vanilla-fingers: the bounds popup is open and the menu state changed {before} -> {now} \
         (`CSMenuManImp+0x90`, one byte per menu window, and the `dl` this handler was passed). A \
         window appearing is one of the four terms that close this dialog; the player's Back is \
         the `dl` term and it has never yet been anything but zero."
    ));
}

/// Host-side stub: there is no menu manager to read off the target.
#[cfg(not(windows))]
fn report_shown_menu_windows(_cancelled: usize) {}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(vkey: i32) -> i16;
    fn MapVirtualKeyW(code: u32, map_type: u32) -> u32;
}

/// Whether one virtual key is down right now, asking only for the bit that is not consumed.
#[cfg(windows)]
fn key_is_down(vkey: i32) -> bool {
    // SAFETY: a `user32` call taking one integer and returning one, with no pointer anywhere.
    (unsafe { GetAsyncKeyState(vkey) } & KEY_DOWN_MASK) != 0
}

/// The slot-0 pad's button mask, or `None` when no pad answers. `XInputGetState` is resolved from a
/// module the game already loaded (never `LoadLibrary`); this build loads `xinput1_4.dll` (measured
/// 2026-09-17), with the older names tried after it.
#[cfg(windows)]
fn pad_buttons() -> Option<u16> {
    use core::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::s;

    static CACHED: AtomicUsize = AtomicUsize::new(0);
    const MISSING: usize = usize::MAX;

    let resolved = match CACHED.load(Ordering::SeqCst) {
        0 => {
            // SAFETY: resolving one export from modules that may or may not be loaded.
            let found = unsafe {
                [
                    s!("xinput1_4.dll"),
                    s!("xinput1_3.dll"),
                    s!("xinput9_1_0.dll"),
                ]
                .into_iter()
                .find_map(|name| {
                    GetModuleHandleA(name)
                        .ok()
                        .and_then(|module| GetProcAddress(module, s!("XInputGetState")))
                })
                .map_or(0, |address| address as usize)
            };
            CACHED.store(if found == 0 { MISSING } else { found }, Ordering::SeqCst);
            found
        }
        MISSING => 0,
        address => address,
    };
    if resolved == 0 {
        return None;
    }
    let mut state = [0u8; XINPUT_STATE_SIZE];
    // SAFETY: the resolved `XInputGetState`, called with its own signature and a buffer of exactly
    // the size the struct it fills declares.
    let status = unsafe {
        core::mem::transmute::<usize, unsafe extern "system" fn(u32, *mut u8) -> u32>(resolved)(
            XINPUT_PLAYER_SLOT,
            state.as_mut_ptr(),
        )
    };
    if status != 0 {
        return None;
    }
    Some(u16::from_le_bytes([
        state[XINPUT_BUTTONS_OFFSET],
        state[XINPUT_BUTTONS_OFFSET + 1],
    ]))
}

/// Whether the player is holding a cancel right now, on either input the game itself accepts.
#[cfg(windows)]
fn cancel_is_down() -> bool {
    key_is_down(cancel_key_in_force())
        || pad_buttons().is_some_and(|mask| mask & XINPUT_GAMEPAD_B != 0)
}

/// Name every key and pad button held while the bounds popup waits, on change only, beside the
/// [`cancel_key_in_force`] this code closes on, so a wrong [`MENU_BACK_ACTION`] shows as the two
/// disagreeing (`keys=0x51` on `br-20260918-161158-02c4`).
///
/// # Safety
///
/// `GetAsyncKeyState` takes and returns an integer; bit 0 is never read (see [`KEY_DOWN_MASK`]).
#[cfg(windows)]
fn report_pressed_cancel_inputs() {
    let cancel = cancel_key_in_force();
    let mut held: Vec<String> = Vec::new();
    for vkey in 1..=VK_CENSUS_MAX {
        if key_is_down(vkey) {
            held.push(format!("{vkey:#04x}"));
        }
    }
    let pad = pad_buttons().map_or_else(|| "no pad".to_owned(), |mask| format!("{mask:#06x}"));
    let now = if held.is_empty() {
        format!("keys=none pad={pad}")
    } else {
        format!("keys={} pad={pad}", held.join(","))
    };
    let Ok(mut said) = PRESSED_INPUTS_SAID.lock() else {
        return;
    };
    if said.as_deref() == Some(now.as_str()) {
        return;
    }
    *said = Some(now.clone());
    let bound = menu_back_binding().map_or_else(
        || "unreadable, so the fallback is in force".to_owned(),
        |(pad_code, keyboard_code)| format!("pad code {pad_code}, keyboard word {keyboard_code}"),
    );
    crate::standalone_log(format_args!(
        "vanilla-fingers: the bounds popup is open and what you are holding changed to {now}. Your \
         menu back-out is {} ({:#04x}), read from the game's own key config at action \
         {MENU_BACK_ACTION:#04x} ({bound}), and pad B ({XINPUT_GAMEPAD_B:#06x}) closes it too. \
         Rebind it in Key Bindings and this follows on the next frame.",
        er_invasion_warp_core::keybind::key_name(cancel),
        cancel,
    ));
}

/// Host-side stub: there is no keyboard or pad attached to a test binary.
#[cfg(not(windows))]
fn report_pressed_cancel_inputs() {}

/// Give the bounds popup the back-out the game advertises (`GRHK:110000` key guide) and, in this
/// session, cannot deliver (see the measurement in [`start_invasion_entry`]).
///
/// It only answers; it never writes the step (`0x1407c2c64`'s `movl $0x5, 0x10(%rcx)`). Writing
/// step 5 after the original returned left the dialog at step 2 (run `br-20260918-170827-5e73`),
/// because the function is
///
/// ```text
///   if (cancelled) { ctrl[0x10] = 5; return 1; }
///   ... read the pressed row; if none, return 0 ...
/// ```
///
/// and the back-out is also the `1` the caller gets back, so the detour hands `cancelled = 1` to
/// the original. A press counts only after a release was seen while this popup was up (the press
/// that confirmed the item may still be down), and it is consumed.
#[cfg(windows)]
fn player_backed_out() -> bool {
    use core::sync::atomic::Ordering;

    let down = cancel_is_down();
    let was_down = CANCEL_WAS_DOWN.swap(down, Ordering::SeqCst);
    // A release, at any point while the dialog is up, is what arms the detector.
    if !down {
        CANCEL_RELEASED_SINCE_OPEN.store(true, Ordering::SeqCst);
        return false;
    }
    // Still the press that raised the popup: it has never been let go, so this is not a new one.
    if was_down || !CANCEL_RELEASED_SINCE_OPEN.load(Ordering::SeqCst) {
        return false;
    }
    CANCEL_RELEASED_SINCE_OPEN.store(false, Ordering::SeqCst);
    true
}

/// Host-side stub: there is no input to read.
#[cfg(not(windows))]
fn player_backed_out() -> bool {
    false
}

/// Arm the detour that takes the bounds popup's answer. Idempotent and fail-closed.
///
/// # Safety
///
/// Game task thread, after the module base resolves.
#[cfg(windows)]
pub unsafe fn install_bounds_popup_takeover() -> bool {
    use core::sync::atomic::{AtomicUsize, Ordering};

    static REFUSAL_SAID: AtomicUsize = AtomicUsize::new(0);

    if ORIG_START_INVASION.load(Ordering::SeqCst) != 0 {
        return true;
    }
    // SAFETY: game task thread; the seam checks its own prologue and refuses otherwise.
    let address = match unsafe { crate::map_seams::verify_seam(&START_VANILLA_INVASION) } {
        Ok(address) => address,
        Err(error) => {
            if REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "vanilla-fingers: refused {} -- {error}. The fingers are usable but their \
                     popup still drives vanilla matchmaking, which reaches nobody in a Seamless \
                     session. Printed once.",
                    START_VANILLA_INVASION.name
                ));
            }
            return false;
        }
    };
    let hook = match unsafe {
        er_hook::MhHook::new(
            address as *mut core::ffi::c_void,
            start_invasion_entry as *mut core::ffi::c_void,
        )
    } {
        Ok(hook) => hook,
        Err(status) => {
            crate::standalone_log(format_args!(
                "vanilla-fingers: failed to create the bounds-popup detour @0x{address:x} -- \
                 {status:?}. The address resolved and its prologue matched."
            ));
            return false;
        }
    };
    ORIG_START_INVASION.store(hook.trampoline() as usize, Ordering::SeqCst);
    // SAFETY: the hook was created above; enabling is MinHook's own queued path.
    if unsafe { hook.queue_enable() }.is_err() {
        ORIG_START_INVASION.store(0, Ordering::SeqCst);
        return false;
    }
    // SAFETY: applies the queue this function just added to.
    match unsafe { er_hook::MH_ApplyQueued() } {
        er_hook::MH_STATUS::MH_OK => {
            crate::standalone_log(format_args!(
                "vanilla-fingers: armed the bounds-popup takeover on {} @0x{address:x}. Both rows \
                 keep a pool -- vanilla's own `Nearby only` scopes to a region, not one block.",
                START_VANILLA_INVASION.name
            ));
            true
        }
        status => {
            ORIG_START_INVASION.store(0, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "vanilla-fingers: MH_ApplyQueued refused the bounds-popup detour -- {status:?}"
            ));
            false
        }
    }
}

/// Take the player's `Yes` on `Cancel invasion of other world?` and stop the search this mod is
/// running too. The original runs first and calls vanilla's `BreakInManager` search off; ours is a
/// different search the same item started.
///
/// `cancelled` (the popup's back-out) passes straight through; past that, the step and the item
/// gate as on the start path. There is no test on [`crate::local_invasion_filter::finger_reach`]: a
/// search that handed its far half to Seamless holds `FINGER_REACH_NONE` while still running, and
/// every step below is a no-op with nothing to stop.
///
/// # Safety
///
/// Called by MinHook in place of the game's function, on the game's own menu thread.
#[cfg(windows)]
unsafe extern "system" fn cancel_invasion_entry(
    ctrl: usize,
    cancelled: usize,
    popup: usize,
    spare: usize,
) -> usize {
    use core::sync::atomic::Ordering;

    let orig = ORIG_CANCEL_INVASION.load(Ordering::SeqCst);
    if orig == 0 {
        return 0;
    }
    // SAFETY: the trampoline stored for this exact target, called with its own arguments.
    let answer = unsafe {
        core::mem::transmute::<usize, er_hook::UnionFn>(orig)(ctrl, cancelled, popup, spare)
    };
    if cancelled & 0xff != 0 {
        return answer;
    }
    // SAFETY: one dword inside the object the game just finished writing, fault-closed.
    let Some(step) = (unsafe { er_game_base::mem::safe_read_i32(ctrl + CTRL_STEP_OFFSET) }) else {
        return answer;
    };
    if !CTRL_STEP_CHOSE_ROW.contains(&step) {
        return answer;
    }
    // SAFETY: one dword inside the same object, fault-closed.
    let selected = unsafe { er_game_base::mem::safe_read_i32(ctrl + CTRL_SELECTED_GOODS) }
        .map(|item| item as u32);
    let Some(selected) = selected.filter(|item| routes_the_range_popup(*item)) else {
        return answer;
    };
    // Retires the whole search, recital and banner latch included.
    crate::local_invasion_filter::stand_down_hunt(
        "you used the finger again and confirmed the invasion search should be called off",
    );
    crate::lobby_preflight::end_search();
    announce_search_called_off();
    crate::standalone_log(format_args!(
        "vanilla-fingers: the player called the invasion search off from the finger's own cancel \
         prompt (step={step}, selectedGoodsItemId={selected:#x}). The re-search loop, the finger's \
         range override, the nearby sweep, the band ladder and the place recital are all retired, \
         and Seamless's own search is cancelled where its state still offers a Cancel row."
    ));
    answer
}

/// Whether the address this seam resolves to is the call-off handler and not its start-path twin
/// (see [`CANCEL_VANILLA_INVASION`]).
///
/// # Safety
///
/// Game task thread. Reads a window of the running image through the fault-closed reader.
#[cfg(windows)]
unsafe fn the_cancel_seam_is_not_its_twin(address: usize) -> bool {
    let mut body = [0_u8; TWIN_TEST_WINDOW];
    // SAFETY: a read of mapped executable bytes through the fault-closed reader.
    if !unsafe { er_game_base::mem::read_bytes(address, &mut body) } {
        return false;
    }
    !body
        .windows(IS_BREAK_IN_MULTI_REGION_WRITE.len())
        .any(|window| window == IS_BREAK_IN_MULTI_REGION_WRITE)
}

/// Arm the detour that takes the finger's own call-off prompt. Idempotent and fail-closed, also
/// refusing an address that reads as the start-path twin.
///
/// # Safety
///
/// Game task thread, after the module base resolves.
#[cfg(windows)]
pub unsafe fn install_cancel_prompt_takeover() -> bool {
    use core::sync::atomic::{AtomicUsize, Ordering};

    static REFUSAL_SAID: AtomicUsize = AtomicUsize::new(0);

    if ORIG_CANCEL_INVASION.load(Ordering::SeqCst) != 0 {
        return true;
    }
    // SAFETY: game task thread; the seam checks its own prologue and refuses otherwise.
    let address = match unsafe { crate::map_seams::verify_seam(&CANCEL_VANILLA_INVASION) } {
        Ok(address) => address,
        Err(error) => {
            if REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "vanilla-fingers: refused {} -- {error}. Using a finger a second time still \
                     calls vanilla's own search off, but this mod's search keeps running behind \
                     it and the place recital keeps reciting. Printed once.",
                    CANCEL_VANILLA_INVASION.name
                ));
            }
            return false;
        }
    };
    // SAFETY: game task thread; the reader is fault-closed and the window is bounded.
    if !unsafe { the_cancel_seam_is_not_its_twin(address) } {
        if REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
            crate::standalone_log(format_args!(
                "vanilla-fingers: refused {} @0x{address:x} -- the body writes \
                 `isBreakInMultiRegion`, which only the start-path twin does, so this seam's rva \
                 points at {}. Installing here would stand every search down one frame after \
                 arming it. Printed once.",
                CANCEL_VANILLA_INVASION.name, START_VANILLA_INVASION.name
            ));
        }
        return false;
    }
    let hook = match unsafe {
        er_hook::MhHook::new(
            address as *mut core::ffi::c_void,
            cancel_invasion_entry as *mut core::ffi::c_void,
        )
    } {
        Ok(hook) => hook,
        Err(status) => {
            crate::standalone_log(format_args!(
                "vanilla-fingers: failed to create the cancel-prompt detour @0x{address:x} -- \
                 {status:?}. The address resolved and its prologue matched."
            ));
            return false;
        }
    };
    ORIG_CANCEL_INVASION.store(hook.trampoline() as usize, Ordering::SeqCst);
    // SAFETY: the hook was created above; enabling is MinHook's own queued path.
    if unsafe { hook.queue_enable() }.is_err() {
        ORIG_CANCEL_INVASION.store(0, Ordering::SeqCst);
        return false;
    }
    // SAFETY: applies the queue this function just added to.
    match unsafe { er_hook::MH_ApplyQueued() } {
        er_hook::MH_STATUS::MH_OK => {
            crate::standalone_log(format_args!(
                "vanilla-fingers: armed the cancel-prompt takeover on {} @0x{address:x}. Using a \
                 finger a second time now stops this mod's search as well as vanilla's.",
                CANCEL_VANILLA_INVASION.name
            ));
            true
        }
        status => {
            ORIG_CANCEL_INVASION.store(0, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "vanilla-fingers: MH_ApplyQueued refused the cancel-prompt detour -- {status:?}"
            ));
            false
        }
    }
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn install_cancel_prompt_takeover() -> bool {
    false
}

/// Say on screen that the search the player just called off has stopped.
#[cfg(windows)]
fn announce_search_called_off() {
    use core::sync::atomic::{AtomicUsize, Ordering};

    static CALLED_OFF_BANNER_FAILED: AtomicUsize = AtomicUsize::new(0);

    let text = "Invasion search called off";
    // SAFETY: the game's menu thread with the menu up, the same surface `announce_search` uses --
    // the prompt the player just answered is still the thing on screen.
    if unsafe { crate::announce::show(text) } {
        return;
    }
    if CALLED_OFF_BANNER_FAILED.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "vanilla-fingers: could not show the called-off banner (\"{text}\") -- the message \
             functions did not verify, or the menu is not up. The search is still stopped; only \
             the on-screen notice is missing. Printed once."
        ));
    }
}

/// Host-side stub.
#[cfg(not(windows))]
fn announce_search_called_off() {}

/// Say on screen that the search has started, naming the row pressed: vanilla's own notice never
/// appears for these fingers (run `br-20260916-010050-862f`: nothing on screen for 18 s of
/// `SEARCHING`).
#[cfg(windows)]
fn announce_search(range: SearchRange) {
    use core::sync::atomic::{AtomicUsize, Ordering};

    static BANNER_FAILED: AtomicUsize = AtomicUsize::new(0);

    let text = match range {
        SearchRange::NearbyOnly => "Searching for a world nearby",
        SearchRange::BothNearAndFar => "Searching for a world, near and far",
    };
    // SAFETY: the game's menu thread with the menu up, which is this surface's stated contract --
    // the popup the player just answered is still the thing on screen.
    if unsafe { crate::announce::show(text) } {
        return;
    }
    if BANNER_FAILED.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "vanilla-fingers: could not show the search banner (\"{text}\") -- the message \
             functions did not verify, or the menu is not up. The search is still armed; only the \
             on-screen notice is missing. Printed once."
        ));
    }
}

/// Say on screen that the search did not start. A player-facing line says what happened to what
/// the player did, never naming a pointer, a session, a detour or Seamless's internals.
#[cfg(windows)]
fn announce_search_refused() {
    use core::sync::atomic::{AtomicUsize, Ordering};

    static REFUSAL_BANNER_FAILED: AtomicUsize = AtomicUsize::new(0);

    let text = "No invasion could be started";
    // SAFETY: the game's menu thread with the menu up, the same surface `announce_search` uses.
    if unsafe { crate::announce::show(text) } {
        return;
    }
    if REFUSAL_BANNER_FAILED.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "vanilla-fingers: could not show the refusal banner (\"{text}\") -- the message \
             functions did not verify, or the menu is not up. Printed once."
        ));
    }
}

/// Host-side stub.
#[cfg(not(windows))]
fn announce_search_refused() {}

#[cfg(test)]
mod tests {
    use super::{
        BOTH_NEAR_AND_FAR_MSG, INVASION_BOUNDS_PROMPT_MSG, NEARBY_ONLY_MSG, SearchRange,
        routes_the_range_popup, with_category,
    };

    /// Anchored against the Lynchpin, whose pair is already known good in `lynchpin_use`: goods
    /// `0x7fde63` is item `0x407fde63`.
    #[test]
    fn the_item_id_is_the_goods_id_with_its_category() {
        assert_eq!(with_category(0x7f_de63), 0x407f_de63);
        assert_eq!(with_category(102), 0x4000_0066);
        assert_eq!(with_category(111), 0x4000_006f);
    }

    /// All three fingers raise the same dialog, so all three route; nothing else does.
    #[test]
    fn every_finger_routes_and_nothing_else_does() {
        for goods in [102, 111, 112] {
            assert!(routes_the_range_popup(with_category(goods)));
        }
        assert!(!routes_the_range_popup(0x407f_de63));
    }

    /// Neither button collapses to a single block; they differ only in whether the search may stop
    /// being near (vanilla's `isBreakInMultiRegion`).
    #[test]
    fn neither_choice_ever_searches_one_block() {
        assert_eq!(SearchRange::NearbyOnly.as_config(3), (3, false));
        assert_eq!(SearchRange::BothNearAndFar.as_config(3), (3, true));
        for radius in 1..=3 {
            let (near, everywhere) = SearchRange::NearbyOnly.as_config(radius);
            assert_eq!(near, radius, "`Nearby only` keeps the pool it was given");
            assert!(!everywhere, "`Nearby only` never drops the filter");
        }
    }

    /// The buttons are identified by their own message ids, and the leave-invasion prompt next
    /// door is not one of them.
    #[test]
    fn each_button_is_named_by_its_message_id() {
        assert_eq!(
            SearchRange::from_message_id(NEARBY_ONLY_MSG),
            Some(SearchRange::NearbyOnly)
        );
        assert_eq!(
            SearchRange::from_message_id(BOTH_NEAR_AND_FAR_MSG),
            Some(SearchRange::BothNearAndFar)
        );
        assert_eq!(
            SearchRange::from_message_id(INVASION_BOUNDS_PROMPT_MSG),
            None
        );
        // `Cancel invasion of other world?` -- the leave prompt, which has an activation window.
        assert_eq!(SearchRange::from_message_id(20_000_011), None);
    }
}
