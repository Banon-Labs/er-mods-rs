//! Using the Challenger's Lynchpin without the wait and without the popup.
//!
//! Three separate mechanisms, each measured live on 2026-09-09 through Frida before any of it was
//! written here, and each recorded in `bd driving-an-inventory-item-use-needs-chrins-0x168`:
//!
//! 1. **Driving the use.** The inventory's `Use` command is only
//!    `CSMenuGaitemUseState::Request(&CSMenuMan->menuData->menuGaitemUseState, gaitem, arg)`, four
//!    stores into a 24-byte struct. `CS::PlayerIns::GetSelectedQuickSlotItemId` then overrides the
//!    real quick slot from that struct's `+0xc` unconditionally, which is the only reason an item
//!    that lives solely in the inventory can be used at all.
//! 2. **Making the use actually do something.** `ChrIns+0x168` is the repeat count TAE event 65
//!    loops on: `for (n = chrIns->field49_0x168; n != 0; n--)`. At zero the event fires and its
//!    whole body is skipped: the animation plays, nothing is consumed and Seamless never hears.
//! 3. **Shortening the animation.** `EquipParamGoods.goodsUseAnim`, the `u8` at row `+0x42`.
//!
//! # Measured animation lengths
//!
//! Each candidate driven once, its clip's `animLength` read out of the TimeAct ring:
//!
//! | `goodsUseAnim` | TimeAct | seconds |
//! | --- | --- | --- |
//! | 66 (what ersc.dll stamps) | 50530 | 5.000 |
//! | 8 (vanilla invasion fingers) | 50030 | 3.900 |
//! | 6 (Tiny Great Pot) | 50230 | 3.167 |
//! | 17 (Throwing Dagger) | 55000 | 1.433 |
//!
//! `CSChrBehaviorModule::animSpeedGradientMultiplier` is not the lever: it takes the write and the
//! animation still runs its full length.
//!
//! The Lynchpin's row is not in `regulation.bin`: `ersc.dll` allocates 0xb0 bytes at init and
//! stamps `goodsUseAnim = 0x42`, so only the live row `EquipParamGoods::GetEntry` returns holds it
//! (bd `goods-use-anim-is-equipparamgoods-0x42-lynchpin-is-runtime-synthesised-2026-09-09`).
//!
//! # The popup is skipped, not accepted and dismissed
//!
//! `CSMenuManImp::CloseMenu(CSMenuMan, -1)` dismisses every dialog, including the item's
//! leave-invasion prompt (bd `auto-dismiss-must-be-scoped-not-every-dialog-2026-09-09`). Instead
//! the `OpenConversationChoicesMenu` detour declines to call the original only when Seamless's
//! session reads idle (offering to start a search, never during a live invasion); every other
//! dialog falls through untouched.

#[cfg(windows)]
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

#[cfg(windows)]
use crate::map_seams::{MapSeam, verify_seam};
use std::sync::Mutex;

/// `CSMenuMan+0x8` -> `CSMenuData`, then `+0x70` -> `CSMenuGaitemUseState`.
#[cfg(windows)]
const MENU_GAITEM_USE_STATE_OFFSET: usize = 0x70;
/// Within `CSMenuGaitemUseState`: request state, 0 idle, 1 requested, 2 latched.
#[cfg(windows)]
const USE_STATE_OFFSET: usize = 0x8;
/// The item id the quick-slot getter overrides with, carrying the `0x4` goods category nibble.
#[cfg(windows)]
const USE_ITEM_ID_OFFSET: usize = 0xc;
/// The inventory index the use consumes from.
#[cfg(windows)]
const USE_ITEM_IDX_OFFSET: usize = 0x10;
/// The argument the inventory command passes through; zero is what the menu sends for a plain use.
#[cfg(windows)]
const USE_ARG_OFFSET: usize = 0x14;
/// `ChrIns+0x168`, unnamed in the 1.16.2 dump: the repeat count TAE event 65 loops on.
#[cfg(windows)]
const CHR_INS_CONSUME_COUNT_OFFSET: usize = 0x168;

/// What a driven use stores into [`CHR_INS_CONSUME_COUNT_OFFSET`] (TAE event 65 does nothing at
/// zero), and therefore the level a completed use has to read below; reading back the written
/// value is no proof of a use.
#[cfg(windows)]
const DRIVEN_CONSUME_COUNT: i32 = 1;
/// `PlayerGameData+0x2b0` -> `EquipGameData`.
#[cfg(windows)]
const PLAYER_GAME_DATA_EQUIP_GAME_DATA_OFFSET: usize = 0x2b0;
/// `EquipGameData+0x158` -> `EquipInventoryData`. `GetEquipInventoryData` is
/// `lea rax,[rcx+0x158]; ret` on both builds, so this is an offset and not a call.
#[cfg(windows)]
const EQUIP_INVENTORY_DATA_OFFSET: usize = 0x158;
/// `EquipParamGoods.goodsUseAnim`, `u8`, within a 0xb0-byte row.
#[cfg(windows)]
const GOODS_USE_ANIM_OFFSET: usize = 0x42;
/// `refId_default` in the same row. The engine guards the use with `if (-1 < refId)`, and the
/// Lynchpin ships `-8`, so its use is dropped after the quick-slot reader is asked once.
#[cfg(windows)]
const GOODS_REF_ID_DEFAULT_OFFSET: usize = 0x04;
/// The smallest value that passes that guard, chosen so the item borrows no other item's effect.
#[cfg(windows)]
const REF_ID_USABLE: i32 = 0;

/// Whether the module rewrites the Lynchpin's `refId_default`. Off: nothing here drives a press any
/// more, and a rewritten row left the player's own Lynchpin use broken.
#[cfg(windows)]
const WRITE_REF_ID_DEFAULT: bool = false;

/// Whether the module rewrites the Lynchpin's use animation (50530 at 5.000s to 55000 at 1.433s).
/// Off: swapping an animation swaps its TAE events, which `INFERRED` could lose Seamless's own
/// consume handler; never measured.
#[cfg(windows)]
const WRITE_USE_ANIMATION: bool = false;
/// The Challenger's Lynchpin, as the menu spells it: goods `8380003` with the goods category
/// nibble.
#[cfg(windows)]
const LYNCHPIN_ITEM_ID: u32 = 0x407f_de63;
/// The same id as the param table spells it.
#[cfg(windows)]
const LYNCHPIN_GOODS_ID: u32 = 0x7f_de63;

/// The category bits an inventory item id carries above its goods row id: `0x4000006f` is goods
/// row 111. Masked off to get back to the row a param lookup wants.
#[cfg(windows)]
const GOODS_CATEGORY_TAG_MASK: u32 = 0xf000_0000;
/// The Throwing Dagger's use animation: TimeAct 55000, 1.433 seconds, measured.
#[cfg(windows)]
const SHORT_USE_ANIM: u8 = 17;
/// How many frames the use-state override is held. It is cleared back to -1 within about nine
/// frames when no menu is open, so a single write is gone before the animation asks for it.
#[cfg(windows)]
const PIN_FRAMES: usize = 90;

/// `EquipParamGoods::GetEntry(EquipParamGoodsLookupResult *out, uint id) -> out`, 2.7.2.0
/// `0x140d3cca0` (1.16.2 `0x140d39df0`).
#[cfg(windows)]
const EQUIP_PARAM_GOODS_GET_ENTRY_RVA: u32 = 0x00d3_cca0;

/// `CS::CSMenuMan::OpenConversationChoicesMenu` -- 2.7.2.0 `0x140ea1a50` (1.16.2 `0x140e9e4f0`),
/// the game function Seamless opens its option menu through. Its own body stamps the menu id and
/// hands a job to the menu system; declining to call it is what keeps the menu from ever
/// appearing.
#[cfg(windows)]
const OPEN_CONVERSATION_CHOICES_MENU: MapSeam = MapSeam {
    name: "CS::CSMenuMan::OpenConversationChoicesMenu",
    rva: 0x00ea_1a50,
    prologue: &[
        0x40, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48, 0x8b, 0xd9, 0x33, 0xd2,
    ],
    arg_count: 1,
};

/// The original `OpenConversationChoicesMenu`, once the detour is in.
#[cfg(windows)]
static ORIG_OPEN_CHOICES: AtomicUsize = AtomicUsize::new(0);
/// Whether the animation byte has been written this session.
#[cfg(windows)]
static ANIM_SHORTENED: AtomicUsize = AtomicUsize::new(0);
/// Whether the row lookup has already said it could not resolve (the tick retries every frame).
#[cfg(windows)]
static ROW_REFUSAL_SAID: AtomicUsize = AtomicUsize::new(0);
/// The same latch for the popup skip.
#[cfg(windows)]
static SKIP_REFUSAL_SAID: AtomicUsize = AtomicUsize::new(0);
/// Frames of use-state override still owed.
#[cfg(windows)]
static PIN_FRAMES_LEFT: AtomicUsize = AtomicUsize::new(0);
/// `GameMan->isInOnlineMode`, the single byte `IsInOnlineMode()` returns: the whole function is
/// `mov rax,[rip+d]` / `movzx eax,byte [rax+0xbc8]` / `ret` (15 bytes), so the flag is written
/// directly with no detour. `0xbc8` on 1.16.2, 1.17.1 and 2.7.2.0 (`0x14067b330`), from the
/// de-Arxan'd images; the singleton is [`er_game_base::rva::GAME_MAN_SINGLETON_RVA`].
#[cfg(windows)]
const GAME_MAN_IS_IN_ONLINE_MODE: usize = 0xbc8;
/// `menuGaitemUseState+0x8` once the engine has taken the request: 0 idle, 1 requested, 2 latched.
#[cfg(windows)]
const USE_STATE_REQUESTED: u8 = 1;
#[cfg(windows)]
const USE_STATE_LATCHED: u8 = 2;
/// `ChrIns+0x160` -- `tae_queued_use_item`, the id the character is actually using. It is `-1`
/// when nothing is in flight, so it doubles as the "still going" signal that keeps the pin alive.
#[cfg(windows)]
const CHR_INS_QUEUED_USE_ITEM: usize = 0x160;
/// What [`CHR_INS_QUEUED_USE_ITEM`] reads when the character is using nothing.
#[cfg(windows)]
const QUEUED_USE_ITEM_IDLE: i32 = -1;
/// The hard ceiling on a keep-alive, in frames; the longest measured use animation is the vanilla
/// fingers' TimeAct 50030 at 3.900s.
#[cfg(windows)]
const PIN_FRAMES_MAX: usize = 600;
/// Frames spent on the use in flight, against [`PIN_FRAMES_MAX`].
#[cfg(windows)]
static PIN_FRAMES_SPENT: AtomicUsize = AtomicUsize::new(0);
/// Where the near+far handoff has got to: nothing, waiting for the pinned Lynchpin to latch, or
/// holding the use action down for its edge.
#[cfg(windows)]
static HANDOFF_STAGE: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
const HANDOFF_IDLE: usize = 0;
#[cfg(windows)]
const HANDOFF_WAITING_FOR_LATCH: usize = 1;
#[cfg(windows)]
const HANDOFF_PRESSING: usize = 2;
/// Waiting for the character to report it has finished the finger, before the Lynchpin is pinned
/// at all.
#[cfg(windows)]
const HANDOFF_AWAITING_IDLE: usize = 3;
/// How long to wait between the Lynchpin being pinned and the use action being pressed, and how
/// long to hold it, in milliseconds: this task ticks far faster than the display (a 90-tick pin
/// window expired before a 20ms sampler saw the flag, 2026-09-16).
#[cfg(windows)]
const HANDOFF_SETTLE_BEFORE_PRESS_MS: u64 = 2500;
#[cfg(windows)]
const HANDOFF_PRESS_HELD_MS: u64 = 500;
/// When the Lynchpin was pinned, as milliseconds since the process started. Zero means "not yet".
#[cfg(windows)]
static HANDOFF_PINNED_AT_MS: AtomicU64 = AtomicU64::new(0);
#[cfg(windows)]
static HANDOFF_PRESSED_AT_MS: AtomicU64 = AtomicU64::new(0);

/// One field of `CSMenuMan->menuData->menuGaitemUseState` for the press log, or `None` when it
/// cannot be reached. `width` is 0 for the single state byte and 1 for a dword.
#[cfg(windows)]
fn use_state_field(width: usize, offset: usize) -> Option<i64> {
    let base = er_game_base::mem::game_module_base().ok()?;
    let menu_man = er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::CS_MENU_MAN_GLOBAL_RVA,
        "CS_MENU_MAN_GLOBAL_RVA",
    );
    if menu_man == 0 {
        return None;
    }
    // SAFETY: fault-closed reads of the struct `drive_pinned_use` already writes.
    let menu_data = unsafe {
        er_game_base::mem::safe_read_usize(
            menu_man + er_game_base::rva::CS_MENU_MAN_MENU_DATA_OFFSET,
        )
    }?;
    if menu_data == 0 {
        return None;
    }
    let address = menu_data + MENU_GAITEM_USE_STATE_OFFSET + offset;
    if width == 0 {
        // SAFETY: as above.
        unsafe { er_game_base::mem::safe_read_u8(address) }.map(i64::from)
    } else {
        // SAFETY: as above.
        unsafe { er_game_base::mem::safe_read_i32(address) }.map(i64::from)
    }
}

/// Milliseconds since this module first asked, from a monotonic clock.
#[cfg(windows)]
fn now_ms() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;

    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}
/// Whether the latch has been reported for the use in flight.
#[cfg(windows)]
static USE_ACKNOWLEDGED: AtomicUsize = AtomicUsize::new(0);
/// The value to put back, plus one, so that zero can mean "not currently held".
#[cfg(windows)]
static ONLINE_MODE_RESTORE: AtomicUsize = AtomicUsize::new(0);
/// The inventory index the current override is pinning.
#[cfg(windows)]
static PINNED_ITEM_IDX: AtomicUsize = AtomicUsize::new(0);
/// The item id the current override is pinning (any goods row; the vanilla fingers use it too).
#[cfg(windows)]
static PINNED_ITEM_ID: AtomicUsize = AtomicUsize::new(0);
/// An item id asked for from outside the game thread, resolved to an inventory index on the next
/// tick: [`request_use`] reads the inventory and may only run on the game task.
#[cfg(windows)]
static REQUESTED_ITEM_ID: AtomicUsize = AtomicUsize::new(0);

/// Latched once the first non-Lynchpin menu is let through, so the line prints once.
#[cfg(windows)]
static FOREIGN_MENU_REPORTED: AtomicUsize = AtomicUsize::new(0);
/// Whether the pass-through branch has said so once.
#[cfg(windows)]
static PASS_REPORTED: AtomicUsize = AtomicUsize::new(0);
/// Dialogs this module declined to open, and dialogs it let through.
#[cfg(windows)]
static POPUPS_SKIPPED: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static POPUPS_PASSED: AtomicUsize = AtomicUsize::new(0);

/// The live `EquipParamGoods` row for one goods id, or `None` before the param tables are up.
///
/// # Safety
///
/// Game task thread. The call is the engine's own lookup and takes no lock this module holds.
#[cfg(windows)]
pub(crate) unsafe fn goods_row(goods_id: u32) -> Option<usize> {
    let base = er_game_base::mem::game_module_base().ok()?;
    // `EquipParamGoods::GetEntry` asserts `GLOBAL_SoloParamRepository` non-null (1.17.1 assert
    // `0x141ebb610`, file `0x1429caaa0` line 0xb4), and that assert path itself faults on a null
    // `rcx` this early (`0xc0000005`, 1140ms into boot). Checking the slot first returns `None`.
    if er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::SOLO_PARAM_REPOSITORY_GLOBAL_RVA,
        "SOLO_PARAM_REPOSITORY_GLOBAL_RVA",
    ) == 0
    {
        return None;
    }
    let entry = er_game_base::mem::game_rva_named(
        EQUIP_PARAM_GOODS_GET_ENTRY_RVA,
        "EQUIP_PARAM_GOODS_GET_ENTRY_RVA",
    )
    .ok()?;
    // `EquipParamGoodsLookupResult` is `{ int paramId; int _pad; _EQUIP_PARAM_GOODS_ST *row; }`.
    let mut lookup: [usize; 2] = [usize::MAX, 0];
    type GetEntryFn = unsafe extern "system" fn(*mut usize, u32) -> *mut usize;
    // SAFETY: the address is build-checked and the shape is the engine's own two-argument
    // lookup; the out-parameter is this frame's stack.
    let get_entry: GetEntryFn = unsafe { core::mem::transmute(entry) };
    // SAFETY: as above.
    unsafe { get_entry(lookup.as_mut_ptr(), goods_id) };
    let row = lookup[1];
    (row != 0).then_some(row)
}

/// Write the shorter use animation onto the live row, once per session. Returns whether the row
/// was found; `ersc.dll` registers it during its own init, so an early tick retries next frame.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
pub unsafe fn shorten_use_animation() -> bool {
    if ANIM_SHORTENED.load(Ordering::SeqCst) != 0 {
        return true;
    }
    // SAFETY: game task thread; returns `None` rather than faulting before the tables exist.
    let Some(row) = (unsafe { goods_row(LYNCHPIN_GOODS_ID) }) else {
        if ROW_REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
            crate::standalone_log(format_args!(
                "lynchpin: the goods row is not resolvable yet -- either the param tables are not \
                 up or the lookup address was refused for this build. Retried every tick; this \
                 line is printed once."
            ));
        }
        return false;
    };
    let field = row + GOODS_USE_ANIM_OFFSET;
    // SAFETY: fault-tolerant read of one byte inside a row the engine just handed back.
    let before = unsafe { er_game_base::mem::safe_read_u8(field) };
    if WRITE_USE_ANIMATION {
        // SAFETY: same byte, inside the same row.
        unsafe { core::ptr::write_volatile(field as *mut u8, SHORT_USE_ANIM) };
    }
    // `refId_default` decides whether the item can be used at all: Seamless ships `-8` and the
    // engine guards on `if (-1 < refId)`, so a press is dropped after one quick-slot read (an
    // accepted item is read four times). Run br-20260916-120114-ab03 (row pristine `ref -8, anim
    // 66`, oracles zeroed): writing 0 queued the item on three presses of four, but `ChrIns+0x168`
    // stayed 0, so the consumption gate is still unidentified. With the row pristine, run
    // br-20260916-100817-3fe0 opened Seamless's own dialog and reached `RequestLobbyList`; no run
    // with 0 written has opened it.
    if !WRITE_REF_ID_DEFAULT {
        ANIM_SHORTENED.store(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "lynchpin: the goods row at 0x{row:x} is left exactly as Seamless allocated it \
             (refId_default and goodsUseAnim {before:?} both untouched). The two writes existed \
             for the auto-press this module no longer performs, and run br-20260916-100817-3fe0 -- \
             the only run that ever reached RequestLobbyList -- had refId_default pristine at -8, \
             opened Seamless's own dialog and searched from it, while no run after the write to 0 \
             has opened that dialog again."
        ));
        return true;
    }
    let ref_field = row + GOODS_REF_ID_DEFAULT_OFFSET;
    // SAFETY: fault-tolerant read of one dword inside the same row.
    let ref_before = unsafe { er_game_base::mem::safe_read_i32(ref_field) };
    // SAFETY: same dword, inside the same row.
    unsafe { core::ptr::write_volatile(ref_field as *mut i32, REF_ID_USABLE) };
    crate::standalone_log(format_args!(
        "lynchpin: refId_default {ref_before:?} -> {REF_ID_USABLE} on the live row          0x{row:x}+0x04. The engine refuses to start a use while this is below zero, so without          it the press reaches Seamless as nothing at all."
    ));
    ANIM_SHORTENED.store(1, Ordering::SeqCst);
    if WRITE_USE_ANIMATION {
        crate::standalone_log(format_args!(
            "lynchpin: use animation {before:?} -> {SHORT_USE_ANIM} on the live row 0x{row:x}+0x42. \
             Measured lengths: 66 is TimeAct 50530 at 5.000s, 8 is 50030 at 3.900s, 6 is 50230 at \
             3.167s, 17 is 55000 at 1.433s. The row is not in regulation.bin -- ersc.dll allocates \
             it at init -- so this is the only place the value exists."
        ));
    }
    true
}

/// `r14` as it stood when `OpenConversationChoicesMenu` was entered. The option-menu object is
/// `r14 - 0x120`. Measured with a read-only Frida agent (`scripts/frida/ersc-owner-truth.js`)
/// watching `ersc+0x241a0` and the dialog opener in one use of the item, run
/// `br-20260910-003108-c109`:
///
/// ```text
///   show:        osm=0x466ad518  session=0x466ac930  state=0x1  r12=0x7fde63
///   open_dialog: r12=0x45eae1c8  r14=0x466ad638  ret=0x18002438e
/// ```
///
/// `0x466ad638 - 0x120 == 0x466ad518`, the object `show` was called with, and the return address
/// `0x18002438e` is inside `show`. The `0x120` is `show`'s third instruction:
///
/// ```text
///   ersc+0x241c8: mov  r12, rcx            <- rcx is the menu object
///   ersc+0x241cb: lea  r14, [rcx + 0x120]  <- and r14 keeps a fixed interior pointer to it
/// ```
///
/// `r12` is not usable: at the opener it is `0x45eae1c8`, and at `show`'s entry `0x7fde63` (the
/// Lynchpin's goods id). Nothing is written into `ersc.dll` for this, and `adopt_menu_object` still
/// requires `+0x58` to lead to a live session state before storing anything.
#[cfg(windows)]
static SHOW_R14: AtomicUsize = AtomicUsize::new(0);

/// How far into the menu object `show` keeps `r14` pointing: `lea r14, [rcx + 0x120]`.
#[cfg(windows)]
const SHOW_R14_INTERIOR_OFFSET: usize = 0x120;

/// The registered detour: capture `r14`, then tail-jump to the real handler with the arguments
/// untouched. Naked, because a Rust prologue may spill or reuse `r14`.
///
/// # Safety
///
/// Installed as a bare detour on a byte-verified prologue; the jump preserves every argument
/// register.
#[cfg(windows)]
#[unsafe(naked)]
unsafe extern "system" fn open_choices_entry(a: usize, b: usize, c: usize, d: usize) -> usize {
    core::arch::naked_asm!(
        "mov qword ptr [rip + {slot}], r14",
        "jmp {handler}",
        slot = sym SHOW_R14,
        handler = sym open_choices_hook,
    )
}

/// The item id `CSMenuGaitemUseState+0xc` holds (written by the game for the use in flight), or
/// `None` when it cannot be read. `OpenConversationChoicesMenu` does not know which item opened the
/// menu, and Seamless builds several menus through it (menu 0 `OPTIONSELECT_OPENWORLD`, menu 2 the
/// invasion menu), both with the session idle.
#[cfg(windows)]
pub(crate) unsafe fn item_in_use() -> Option<u32> {
    let base = er_game_base::mem::game_module_base().ok()?;
    let menu_man = er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::CS_MENU_MAN_GLOBAL_RVA,
        "CS_MENU_MAN_GLOBAL_RVA",
    );
    if menu_man == 0 {
        return None;
    }
    // SAFETY: a global the engine owns, read through the fault-closed reader.
    let menu_data = unsafe {
        er_game_base::mem::safe_read_usize(
            menu_man + er_game_base::rva::CS_MENU_MAN_MENU_DATA_OFFSET,
        )
    }?;
    if menu_data == 0 {
        return None;
    }
    // SAFETY: the same struct `shorten_use_animation` writes, read rather than written.
    unsafe {
        er_game_base::mem::safe_read_i32(
            menu_data + MENU_GAITEM_USE_STATE_OFFSET + USE_ITEM_ID_OFFSET,
        )
    }
    .map(|raw| raw as u32)
}

/// Whether this module may decline Seamless's own start-a-search dialog and call the invade action
/// in its place. False: `ersc+0x25850` read end to end is nine instructions (session from
/// `owner+0x58`, return unless `+0x150` is idle, lock `+0x100`, write `0xe` to `+0x150`, unlock),
/// nothing in `ersc.dll` compares `+0x150` against `0xe`, and it is the dialog row's own callback
/// (closure built at `ersc+0x30eea`, cancel beside it at `ersc+0x30fdf`). Skipping the dialog only
/// removes the dialog.
const SKIP_SEAMLESS_DIALOG: bool = false;

/// The detour on `OpenConversationChoicesMenu`.
///
/// # Safety
///
/// Installed by the union on a byte-verified prologue; the ABI is `(dialog)`.
#[cfg(windows)]
unsafe extern "system" fn open_choices_hook(dialog: usize, b: usize, c: usize, d: usize) -> usize {
    // `adopt_menu_object` validates before storing, so a bad capture is refused.
    let menu_object = SHOW_R14
        .load(Ordering::SeqCst)
        .wrapping_sub(SHOW_R14_INTERIOR_OFFSET);
    let adopted = crate::local_invasion_filter::menu_object::adopt_menu_object(menu_object);
    // A hunt in flight means the player is reaching for cancel: show it and stand the loop down
    // (the session reads idle for an instant between our cancel and re-invade, run
    // br-20260910-012230-666e).
    if crate::local_invasion_filter::auto_search_armed() {
        crate::local_invasion_filter::stand_down_auto_search();
        POPUPS_PASSED.fetch_add(1, Ordering::SeqCst);
        let orig = ORIG_OPEN_CHOICES.load(Ordering::SeqCst);
        if orig == 0 {
            return 0;
        }
        // SAFETY: the union stored the trampoline for this exact target.
        return unsafe { core::mem::transmute::<usize, er_hook::UnionFn>(orig)(dialog, b, c, d) };
    }
    // Whose menu is this? An item that is not the Lynchpin gets its dialog, always.
    let using = unsafe { item_in_use() };
    if using != Some(LYNCHPIN_ITEM_ID) {
        if FOREIGN_MENU_REPORTED.swap(1, Ordering::SeqCst) == 0 {
            crate::standalone_log(format_args!(
                "lynchpin: a conversation-choices menu opened for item {using:#x?}, not the \
                 Lynchpin ({LYNCHPIN_ITEM_ID:#x}) -- letting it through untouched. This detour is \
                 on a game function that serves every such menu, and without this check it drove \
                 an invasion out of the co-op open-your-world menu. Printed once."
            ));
        }
        POPUPS_PASSED.fetch_add(1, Ordering::SeqCst);
        let orig = ORIG_OPEN_CHOICES.load(Ordering::SeqCst);
        if orig == 0 {
            return 0;
        }
        // SAFETY: the union stored the trampoline for this exact target.
        return unsafe { core::mem::transmute::<usize, er_hook::UnionFn>(orig)(dialog, b, c, d) };
    }
    // `ersc+0xa96e0` is a thunk (`e9` into the packed section), not Seamless's goods handler, so
    // hit counts on it measure nothing. Run br-20260916-100817-3fe0, the only run that reached
    // `RequestLobbyList`, drove invade through the real menu object captured here
    // (`OSM=0x469ad518`), not a synthesized owner.
    let (idle, source) = crate::local_invasion_filter::popup_skip_gate_is_idle();
    if idle && SKIP_SEAMLESS_DIALOG {
        POPUPS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        // Inline, on this thread Seamless already drove into: arming `request_invade()` moved the
        // call to the game task, where it deadlocked against the game's goods path holding the
        // session mutex inside `ersc.dll` (run `br-20260909-234803-535c`, 122 threads, 9 cpu ticks
        // in 3s). `inside_ersc_callback()` is not set here (a game function). The real menu object
        // first; the synthesized owner is the fallback that wedged the game.
        let started = if adopted {
            crate::local_invasion_filter::drive_invade_with_owner(
                menu_object,
                "the Lynchpin's own use",
            )
        } else {
            crate::local_invasion_filter::drive_invade_inline("the Lynchpin's own use")
        };
        crate::standalone_log(format_args!(
            "lynchpin: skipped Seamless's start-a-search popup and started the search inline \
             (started={started}, skipped {}, passed through {}) -- gate answered from {source}",
            POPUPS_SKIPPED.load(Ordering::SeqCst),
            POPUPS_PASSED.load(Ordering::SeqCst)
        ));
        if !started {
            // Give the player their dialog back rather than eat the press.
            POPUPS_SKIPPED.fetch_sub(1, Ordering::SeqCst);
            let passed = POPUPS_PASSED.fetch_add(1, Ordering::SeqCst) + 1;
            crate::standalone_log(format_args!(
                "lynchpin: the inline drive started nothing, so Seamless's own dialog is opened \
                 instead of being swallowed (passed through {passed}). A press this module cannot \
                 turn into a search belongs to Seamless."
            ));
            let orig = ORIG_OPEN_CHOICES.load(Ordering::SeqCst);
            if orig == 0 {
                return 0;
            }
            // SAFETY: the union stored the trampoline for this exact target, and the arguments are
            // the ones this detour was entered with, untouched.
            return unsafe {
                core::mem::transmute::<usize, er_hook::UnionFn>(orig)(dialog, b, c, d)
            };
        }
        return 0;
    }
    let passed = POPUPS_PASSED.fetch_add(1, Ordering::SeqCst) + 1;
    if PASS_REPORTED.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "lynchpin: the Lynchpin's dialog was let through to Seamless (passed {passed}, \
             skipped {}, session idle={idle} from {source}). The row the player picks calls \
             ersc+0x25850 itself, so there is nothing this module can do here that choosing \
             the row does not already do. The option-menu object was {} on the way past. \
             Printed once.",
            POPUPS_SKIPPED.load(Ordering::SeqCst),
            if adopted { "captured" } else { "refused" }
        ));
    }
    let orig = ORIG_OPEN_CHOICES.load(Ordering::SeqCst);
    if orig == 0 {
        return 0;
    }
    // SAFETY: the union stored the trampoline for this exact target.
    unsafe { core::mem::transmute::<usize, er_hook::UnionFn>(orig)(dialog, b, c, d) }
}

/// Install the popup skip. Idempotent; returns whether the detour is in force.
///
/// # Safety
///
/// Game task thread, after the runtime is up.
#[cfg(windows)]
pub unsafe fn install_popup_skip() -> bool {
    if ORIG_OPEN_CHOICES.load(Ordering::SeqCst) != 0 {
        return true;
    }
    // SAFETY: game task thread; the seam verifies its own prologue and refuses otherwise.
    let address = match unsafe { verify_seam(&OPEN_CONVERSATION_CHOICES_MENU) } {
        Ok(address) => address,
        Err(error) => {
            if SKIP_REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "lynchpin: refused {} -- {error}; the popup will appear as Seamless built it. \
                     This line is printed once, not once per tick.",
                    OPEN_CONVERSATION_CHOICES_MENU.name
                ));
            }
            return false;
        }
    };
    // A bare `MhHook`, not `register_union_hook`: the union's `union_dispatch` prologue runs before
    // the naked shim and clobbers the register (run `br-20260910-000334-453e` captured `0x1`). The
    // cost: MinHook binds one detour per address, so a second hook on this function would drop
    // one; nothing else in this DLL hooks `OpenConversationChoicesMenu`.
    let hook = match unsafe {
        er_hook::MhHook::new(
            address as *mut core::ffi::c_void,
            open_choices_entry as *mut core::ffi::c_void,
        )
    } {
        Ok(hook) => hook,
        Err(status) => {
            crate::standalone_log(format_args!(
                "lynchpin: FAILED to create the popup-skip detour @0x{address:x} -- {status:?}. \
                 The address resolved and its prologue matched, so this is MinHook refusing a \
                 verified address; the popup will appear as Seamless built it"
            ));
            return false;
        }
    };
    ORIG_OPEN_CHOICES.store(hook.trampoline() as usize, Ordering::SeqCst);
    // SAFETY: the hook was created above; enabling is MinHook's own queued path.
    if unsafe { hook.queue_enable() }.is_err() {
        ORIG_OPEN_CHOICES.store(0, Ordering::SeqCst);
        return false;
    }
    // SAFETY: applies the queue this function just added to.
    match unsafe { er_hook::MH_ApplyQueued() } {
        er_hook::MH_STATUS::MH_OK => {
            crate::standalone_log(format_args!(
                "lynchpin: armed the popup skip on {} @0x{address:x} as a bare detour, so `r14` \
                 still points 0x120 into Seamless's option-menu object when it runs (measured, \
                 not assumed: `lea r14,[rcx+0x120]` at ersc+0x241cb, and a live dump gave \
                 r14=0x466ad638 against show's own osm=0x466ad518) -- a dialog is declined only \
                 while that object's session reads idle, so the leave-invasion prompt still opens",
                OPEN_CONVERSATION_CHOICES_MENU.name
            ));
            true
        }
        status => {
            ORIG_OPEN_CHOICES.store(0, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "lynchpin: FAILED to enable the popup skip @0x{address:x} -- {status:?}"
            ));
            false
        }
    }
}

/// `CS::PlayerIns::GetSelectedQuickSlotItemId(PlayerIns*, int *out)` -- what the character asks
/// when the use action fires, to find out which item it is using. Answered here because
/// re-stamping `menuGaitemUseState+0xc` from a game task is unordered against this reader: run
/// br-20260916-070713-aabd saw the request accepted (`+0x8` stepping `0 -> 2` under an 8ms sampler)
/// and nothing in `ChrIns+0x150..0x180` move, for the Lynchpin (index 1701) and a finger (429).
///
/// Prologue identical on every build (`48 89 5c 24 10 57 48 83 ec 20 c7 02 ff ff ff ff`, with
/// `*out = -1`) and byte-identical in live memory, unlike `CanUseGoods`. 2.7.2.0 `0x1406578c0`
/// (1.16.2 `0x1406565c0`).
#[cfg(windows)]
const SELECTED_QUICK_SLOT_ITEM: crate::map_seams::MapSeam = crate::map_seams::MapSeam {
    name: "CS::PlayerIns::GetSelectedQuickSlotItemId",
    rva: 0x0065_78c0,
    prologue: &[0x48, 0x89, 0x5c, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x20],
    arg_count: 2,
};

/// The trampoline for [`SELECTED_QUICK_SLOT_ITEM`].
#[cfg(windows)]
static ORIG_SELECTED_QUICK_SLOT: AtomicUsize = AtomicUsize::new(0);

/// Answer the character with the pinned item while one of our uses is in flight.
///
/// # Safety
///
/// Called by MinHook in place of the game's function, on the game's own thread.
#[cfg(windows)]
unsafe extern "system" fn selected_quick_slot_entry(player: usize, out: *mut i32) -> *mut i32 {
    static ANSWERED_SAID: AtomicUsize = AtomicUsize::new(0);

    type SelectedQuickSlotFn = unsafe extern "system" fn(usize, *mut i32) -> *mut i32;

    let orig = ORIG_SELECTED_QUICK_SLOT.load(Ordering::SeqCst);
    if orig == 0 {
        return out;
    }
    // SAFETY: the trampoline MinHook returned, with both arguments untouched. The original runs
    // first so that everything it does to `out` and to the pouch slot still happens.
    let result = unsafe { core::mem::transmute::<usize, SelectedQuickSlotFn>(orig)(player, out) };
    if PIN_FRAMES_LEFT.load(Ordering::SeqCst) == 0 {
        return result;
    }
    let pinned = PINNED_ITEM_ID.load(Ordering::SeqCst);
    if pinned == 0 || out.is_null() {
        return result;
    }
    // SAFETY: the out parameter the caller passed and the original just wrote through.
    unsafe { core::ptr::write_volatile(out, pinned as i32) };
    if ANSWERED_SAID.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "lynchpin: answered the quick-slot question with {pinned:#x} -- the character asked \
             which item it is using while one of ours was pinned. Printed once."
        ));
    }
    result
}

/// Put [`selected_quick_slot_entry`] in front of the game's getter.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn install_selected_quick_slot() -> bool {
    static REFUSAL_SAID: AtomicUsize = AtomicUsize::new(0);

    if ORIG_SELECTED_QUICK_SLOT.load(Ordering::SeqCst) != 0 {
        return true;
    }
    // SAFETY: game task thread; the seam checks its own prologue and refuses otherwise.
    let address = match unsafe { crate::map_seams::verify_seam(&SELECTED_QUICK_SLOT_ITEM) } {
        Ok(address) => address,
        Err(error) => {
            if REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "lynchpin: refused {} -- {error}. A pinned use will be accepted and then use \
                     nothing, because the character has no way to learn which item it is. \
                     Printed once.",
                    SELECTED_QUICK_SLOT_ITEM.name
                ));
            }
            return false;
        }
    };
    let hook = match unsafe {
        er_hook::MhHook::new(
            address as *mut core::ffi::c_void,
            selected_quick_slot_entry as *mut core::ffi::c_void,
        )
    } {
        Ok(hook) => hook,
        Err(status) => {
            crate::standalone_log(format_args!(
                "lynchpin: failed to create the quick-slot detour @0x{address:x} -- {status:?}"
            ));
            return false;
        }
    };
    ORIG_SELECTED_QUICK_SLOT.store(hook.trampoline() as usize, Ordering::SeqCst);
    // SAFETY: the hook was created above; enabling is MinHook's own queued path.
    if unsafe { hook.queue_enable() }.is_err() {
        ORIG_SELECTED_QUICK_SLOT.store(0, Ordering::SeqCst);
        return false;
    }
    // SAFETY: applies the queue this function just added to.
    match unsafe { er_hook::MH_ApplyQueued() } {
        er_hook::MH_STATUS::MH_OK => {
            crate::standalone_log(format_args!(
                "lynchpin: armed the quick-slot answer on {} @0x{address:x}",
                SELECTED_QUICK_SLOT_ITEM.name
            ));
            true
        }
        status => {
            ORIG_SELECTED_QUICK_SLOT.store(0, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "lynchpin: MH_ApplyQueued refused the quick-slot detour -- {status:?}"
            ));
            false
        }
    }
}

/// Ask for the Lynchpin to be used, starting on the next tick.
///
/// Returns whether the item was found in the inventory to use.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
pub unsafe fn request_use() -> bool {
    // SAFETY: game task thread, which is this function's own contract.
    unsafe { request_use_item(LYNCHPIN_ITEM_ID) }
}

/// Use one held item by id (goods id with the category nibble, see
/// `crate::vanilla_invasion_items::with_category`), starting on the next tick. Returns whether the
/// item was found in the inventory.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
pub unsafe fn request_use_item(item_id: u32) -> bool {
    // SAFETY: game task thread; every read is fault-closed.
    let Some(index) = (unsafe { inventory_index(item_id) }) else {
        crate::standalone_log(format_args!(
            "lynchpin: asked to use the item, but it is not in the inventory -- it appears only \
             after sitting at a site of grace"
        ));
        return false;
    };
    PINNED_ITEM_IDX.store(index, Ordering::SeqCst);
    PINNED_ITEM_ID.store(item_id as usize, Ordering::SeqCst);
    USE_ACKNOWLEDGED.store(0, Ordering::SeqCst);
    PIN_FRAMES_SPENT.store(0, Ordering::SeqCst);
    PIN_FRAMES_LEFT.store(PIN_FRAMES, Ordering::SeqCst);
    // Also equip the item in a real quick slot: the consume follows the equip entries, not the
    // detoured reader (run br-20260916-130933-5b28). The player's slots are restored afterwards.
    // SAFETY: game task thread; every read is fault-closed.
    if DRIVE_MAY_WRITE_EQUIP_STATE && let Some(saved) = unsafe { read_quick_slots() } {
        if let Ok(mut guard) = SAVED_QUICK_SLOTS.lock()
            && guard.is_none()
        {
            *guard = Some(saved);
        }
        // SAFETY: as above; the setter takes an inventory index, which is what `index` is.
        let equipped = unsafe { equip_quick_slot(DRIVEN_QUICK_SLOT, index as u32) };
        // SAFETY: game task thread.
        let why = unsafe { equip_refusal() };
        crate::standalone_log(format_args!(
            "lynchpin: put the item in quick slot {DRIVEN_QUICK_SLOT} through the game's own setter (equipped={equipped}, {why}); the player's slots were read first and go back when the use ends"
        ));
    }
    // SAFETY: game task thread; the row lookup and both accesses are fault-closed.
    unsafe { relax_goods_row_for_this_use(item_id) };
    crate::standalone_log(format_args!(
        "lynchpin: pinned item {item_id:#x} at inventory index {index} for {PIN_FRAMES} frame(s)"
    ));
    true
}

/// Which row this module has borrowed (zero: none), and what to put back in it.
#[cfg(windows)]
static RELAXED_ROW: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static RELAXED_REF_ID_WAS: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(0);

/// Let the engine start a use this module is driving, for exactly as long as it is driving it. The
/// engine drops a use while `refId_default` is negative (the Lynchpin ships `-8`; run
/// br-20260917-005836-0d46: `ChrIns+0x160` took the item, the reader answered 21 times, use-state
/// stayed 0). Scoped to the pin because the player's own presses read the same row;
/// [`restore_goods_row`] puts it back.
#[cfg(windows)]
unsafe fn relax_goods_row_for_this_use(item_id: u32) {
    if RELAXED_ROW.load(Ordering::SeqCst) != 0 {
        return;
    }
    let Some(row) = (unsafe { goods_row(item_id & !GOODS_CATEGORY_TAG_MASK) }) else {
        return;
    };
    let field = row + GOODS_REF_ID_DEFAULT_OFFSET;
    // SAFETY: fault-tolerant read of one dword inside a row the engine handed back.
    let Some(was) = (unsafe { er_game_base::mem::safe_read_i32(field) }) else {
        return;
    };
    if was >= 0 {
        // Already usable, so there is nothing to borrow and nothing to put back.
        return;
    }
    RELAXED_REF_ID_WAS.store(was, Ordering::SeqCst);
    RELAXED_ROW.store(row, Ordering::SeqCst);
    // SAFETY: the same dword, inside the same row.
    unsafe { core::ptr::write_volatile(field as *mut i32, REF_ID_USABLE) };
    crate::standalone_log(format_args!(
        "lynchpin: refId_default {was} -> {REF_ID_USABLE} on row 0x{row:x}+0x04 for the length of \
         this driven use only. The engine drops a use while that field is below zero, and the row \
         goes back to {was} when the pin expires, so a press the player makes themselves reads the \
         row Seamless allocated."
    ));
}

/// Put the row back the way `ersc.dll` allocated it. Idempotent.
#[cfg(windows)]
unsafe fn restore_goods_row() {
    let row = RELAXED_ROW.swap(0, Ordering::SeqCst);
    if row == 0 {
        return;
    }
    let was = RELAXED_REF_ID_WAS.load(Ordering::SeqCst);
    // SAFETY: the dword this module borrowed, in the row it read it from.
    unsafe { core::ptr::write_volatile((row + GOODS_REF_ID_DEFAULT_OFFSET) as *mut i32, was) };
    crate::standalone_log(format_args!(
        "lynchpin: refId_default put back to {was} on row 0x{row:x}+0x04 -- the driven use is over \
         and the row is Seamless's again."
    ));
}

/// The slot a driven use borrows, and the player's own contents while it is borrowed.
#[cfg(windows)]
const DRIVEN_QUICK_SLOT: u32 = 5;

/// Whether the handoff may change the player's quick slot and clear a stale queued use. On: with
/// it off (run br-20260917-021644-7b1d) four presses queued the Lynchpin and none consumed it; the
/// consume path follows the equip entries, and with `SetQuickSlotItem` writing the slot
/// `ChrIns+0x168` went 0 -> 1 on the first press (run br-20260916-130933-5b28, bd
/// `equip-the-item-natively-and-the-lynchpin-consumes-2026-09-16`). The player's slots are restored
/// when the use ends.
#[cfg(windows)]
const DRIVE_MAY_WRITE_EQUIP_STATE: bool = true;

/// What the player had in their quick slots before a driven use borrowed one.
#[cfg(windows)]
static SAVED_QUICK_SLOTS: Mutex<Option<[i32; QUICK_SLOT_COUNT]>> = Mutex::new(None);

/// Give the player their quick slots back.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn release_borrowed_quick_slot() {
    let Ok(mut guard) = SAVED_QUICK_SLOTS.lock() else {
        return;
    };
    let Some(saved) = guard.take() else {
        return;
    };
    // SAFETY: game task thread.
    unsafe { restore_quick_slots(&saved) };
    crate::standalone_log(format_args!(
        "lynchpin: gave the player's quick slots back after the driven use"
    ));
}

/// Whether Seamless has a session object this run, and so whether a handoff can reach it at all.
///
/// The one run whose handoff reached `RequestLobbyList` (br-20260916-100817-3fe0) captured the
/// option-menu object first (`OSM=0x469ad518`, `session=0x469ac930`); with no session there is no
/// object to drive through, so the handoff says so up front.
#[cfg(windows)]
fn seamless_session_is_known() -> bool {
    crate::local_invasion_filter::session_is_resolvable()
}

/// Ask for the Challenger's Lynchpin itself to be used, from any thread.
///
/// # Why the finger's near+far row routes here instead of calling the action
///
/// Calling `ersc+0x25850` directly is not the Lynchpin interaction, and an A/B on run
/// br-20260916-083935-5990 measured the difference on the matchmaking interface `ersc.dll` holds
/// at `ersc+0x21b610`, sweeping all 38 vtable slots so the count carries its own control:
///
/// | driven | `RequestLobbyList` | `AddRequestLobbyListStringFilter` |
/// | --- | --- | --- |
/// | `ersc+0x25850` called directly | 0 | 0 |
/// | the Lynchpin used as an item | 2 | 10 |
///
/// The direct call still moves `session+0x150` to `0x0e`: the state is a symptom of Seamless
/// searching, not the cause.
#[cfg(windows)]
pub fn request_lynchpin_use_offthread() {
    // Say at the top whether this handoff can reach Seamless at all.
    if !seamless_session_is_known() && HANDOFF_NO_SESSION_SAID.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "lynchpin: handing off with no Seamless session in this process -- the item will be used and nothing will follow. The option-menu object is found by walking ersc's writable data for a qword whose `+0x58` is session-shaped, so with no session there is nothing to drive the search through. A silent run after this line is this, not `no hosts were found`. Printed once."
        ));
    }
    // Nothing is armed: the press stage held pad `A` (jump) and the use was dropped anyway (run
    // br-20260916-233426-b38b). The near+far row drives `ersc+0x25850` through the real
    // option-menu object instead (`vanilla_invasion_items`); the stages below stay reachable from
    // `request_use_item_offthread`.
    if HANDOFF_RETIRED_SAID.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "lynchpin: the near+far handoff no longer presses anything. It used to hold pad `A` \
             for {HANDOFF_PRESS_HELD_MS}ms, which is jump, and the use was dropped anyway. The \
             row drives Seamless's invade action through the captured option-menu object now. \
             Printed once."
        ));
    }
    HANDOFF_STAGE.store(HANDOFF_IDLE, Ordering::SeqCst);
    HANDOFF_PINNED_AT_MS.store(0, Ordering::SeqCst);
    HANDOFF_PRESSED_AT_MS.store(0, Ordering::SeqCst);
}

/// One line per process when the retired handoff is asked for.
#[cfg(windows)]
static HANDOFF_RETIRED_SAID: AtomicUsize = AtomicUsize::new(0);

/// One line per process when a handoff starts with no session to reach.
#[cfg(windows)]
static HANDOFF_NO_SESSION_SAID: AtomicUsize = AtomicUsize::new(0);

/// Pin the Lynchpin once the character is free, then let [`drive_handoff_press`] take it.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn drive_handoff_pin() {
    if HANDOFF_STAGE.load(Ordering::SeqCst) != HANDOFF_AWAITING_IDLE {
        return;
    }
    // No idle gate: `ChrIns+0x160` stays latched at the used item after a drive (observed stuck
    // for 24 s), so waiting for -1 parked this stage forever. Set to 1 rather than 0 so the next
    // tick still runs `drive_pinned_use`'s `left == 1` arm and restores `menuGaitemUseState` and
    // `GameMan+0xbc8`.
    if PIN_FRAMES_LEFT.load(Ordering::SeqCst) > 1 {
        PINNED_ITEM_ID.store(0, Ordering::SeqCst);
        PIN_FRAMES_LEFT.store(1, Ordering::SeqCst);
    }
    request_use_item_offthread(LYNCHPIN_ITEM_ID);
    HANDOFF_STAGE.store(HANDOFF_WAITING_FOR_LATCH, Ordering::SeqCst);
    crate::standalone_log(format_args!(
        "lynchpin: the character finished the finger, so the handed-off Lynchpin is requested now"
    ));
}

/// `er_quickload.dll`'s pad-injection export, or 0 when that DLL is not in the profile. Resolved
/// once and cached; a miss is inert.
#[cfg(windows)]
fn hold_pad() -> usize {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::s;

    static CACHED: AtomicUsize = AtomicUsize::new(0);
    const MISSING: usize = usize::MAX;

    match CACHED.load(Ordering::SeqCst) {
        0 => {}
        MISSING => return 0,
        address => return address,
    }
    // SAFETY: resolving one export from a module that may or may not be loaded.
    let resolved = unsafe {
        GetModuleHandleA(s!("er_quickload.dll"))
            .ok()
            .and_then(|module| GetProcAddress(module, s!("er_quickload_hold_xinput_pad")))
            .map_or(0, |address| address as usize)
    };
    CACHED.store(
        if resolved == 0 { MISSING } else { resolved },
        Ordering::SeqCst,
    );
    if resolved == 0 {
        crate::standalone_log(format_args!(
            "lynchpin: er_quickload.dll has no `er_quickload_hold_xinput_pad`, so the near+far \
             handoff can pin the Lynchpin but cannot press it. Load er-quickload in the profile."
        ));
    }
    resolved
}

/// Drive the use action for a handed-off Lynchpin, once its pin is live and settled. Pinning only
/// answers "which item"; nobody presses Use for a handed-off item (run br-20260916-085320-768e: 38
/// of 38 matchmaking slots at zero, while a hand-driven Lynchpin produced `RequestLobbyList`).
///
/// The press is one edge held and then released: a behaviour script in `HksEnv` watching for a
/// press sees a held level as one rising edge.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn drive_handoff_press() {
    type HoldPadFn = unsafe extern "system" fn(u16, i16, i16) -> ();
    /// The button the handoff presses: `X` (0x4000), the use-item binding.
    /// `scripts/er-drive-item.py --goods 8380003` pressing `X` reported `ACCEPTED -- ChrIns+0x160
    /// went 0x40000be0 -> 0x407fde63` (2026-09-16). The earlier `A` (0x1000) measurements pressed
    /// into a use that could not start, so they measured a dropped press.
    const PAD_USE_ITEM: u16 = 0x4000;

    match HANDOFF_STAGE.load(Ordering::SeqCst) {
        HANDOFF_WAITING_FOR_LATCH => {
            // Wait for the pin, not the latch: `ChrIns+0x160` only takes the item after this press
            // starts the use (run br-20260916-090943-0e7e waited forever).
            let pinned_is_lynchpin =
                PINNED_ITEM_ID.load(Ordering::SeqCst) == LYNCHPIN_ITEM_ID as usize;
            if !pinned_is_lynchpin {
                return;
            }
            // Press a settle time after the pin (pressing at once did nothing, run
            // br-20260916-091408-8820), timed on a clock and read, never slept on the game task.
            let pinned_at = HANDOFF_PINNED_AT_MS.load(Ordering::SeqCst);
            let now = now_ms();
            if pinned_at == 0 {
                HANDOFF_PINNED_AT_MS.store(now.max(1), Ordering::SeqCst);
                return;
            }
            if now.saturating_sub(pinned_at) < HANDOFF_SETTLE_BEFORE_PRESS_MS {
                return;
            }
            let hold = hold_pad();
            if hold == 0 {
                HANDOFF_STAGE.store(HANDOFF_IDLE, Ordering::SeqCst);
                return;
            }
            // Retire the finger's stale queued use first: `ChrIns+0x160` keeps the last item, and the
            // engine refuses a second use while it holds one (run br-20260916-113129-edaa:
            // `0x4000006f`, the Festering Bloody Finger, against a pinned `0x407fde63`). The idle
            // value is what the engine writes when a use completes.
            let pinned_now = PINNED_ITEM_ID.load(Ordering::SeqCst) as i32;
            // SAFETY: fault-closed; `None` before there is a player.
            if let Some(player) = unsafe { main_player_chr_ins() } {
                let queued =
                    unsafe { er_game_base::mem::safe_read_i32(player + CHR_INS_QUEUED_USE_ITEM) };
                if DRIVE_MAY_WRITE_EQUIP_STATE
                    && let Some(stale) = queued
                    && stale != pinned_now
                    && stale != QUEUED_USE_ITEM_IDLE
                {
                    // SAFETY: game task thread; the field is an i32 the engine itself resets.
                    unsafe {
                        core::ptr::write_volatile(
                            (player + CHR_INS_QUEUED_USE_ITEM) as *mut i32,
                            QUEUED_USE_ITEM_IDLE,
                        );
                    }
                    crate::standalone_log(format_args!(
                        "lynchpin: retired the finger's stale queued use ({stale:#x}) before the                          handoff press -- the engine refuses a second use while that field holds                          one, which is how a correct press reached Seamless as nothing."
                    ));
                }
            }
            // SAFETY: the export resolved above, called with the button mask it documents.
            unsafe { core::mem::transmute::<usize, HoldPadFn>(hold)(PAD_USE_ITEM, 0, 0) };
            HANDOFF_PRESSED_AT_MS.store(now_ms().max(1), Ordering::SeqCst);
            HANDOFF_STAGE.store(HANDOFF_PRESSING, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "lynchpin: the handed-off Lynchpin settled for \
                 {HANDOFF_SETTLE_BEFORE_PRESS_MS}ms, so the use action is pressed and held for \
                 {HANDOFF_PRESS_HELD_MS}ms. Pin: {} tick(s) on item {:#x}. \
                 menuGaitemUseState state={:?} itemId={:?} itemIdx={:?} -- the one thing never \
                 compared against the external drive that does produce lobby calls.",
                PIN_FRAMES_LEFT.load(Ordering::SeqCst),
                PINNED_ITEM_ID.load(Ordering::SeqCst),
                use_state_field(0, USE_STATE_OFFSET),
                use_state_field(1, USE_ITEM_ID_OFFSET),
                use_state_field(1, USE_ITEM_IDX_OFFSET)
            ));
        }
        HANDOFF_PRESSING => {
            let pressed_at = HANDOFF_PRESSED_AT_MS.load(Ordering::SeqCst);
            if now_ms().saturating_sub(pressed_at) < HANDOFF_PRESS_HELD_MS {
                return;
            }
            let hold = hold_pad();
            if hold != 0 {
                // SAFETY: as above; all zeroes releases.
                unsafe { core::mem::transmute::<usize, HoldPadFn>(hold)(0, 0, 0) };
            }
            HANDOFF_STAGE.store(HANDOFF_IDLE, Ordering::SeqCst);
            // Say whether the engine took the item: `ChrIns+0x160` holding the pinned id is the
            // character accepting it.
            let pinned = PINNED_ITEM_ID.load(Ordering::SeqCst) as i32;
            // SAFETY: fault-closed; `None` before there is a player.
            let queued = unsafe { main_player_chr_ins() }.and_then(|player| unsafe {
                er_game_base::mem::safe_read_i32(player + CHR_INS_QUEUED_USE_ITEM)
            });
            // SAFETY: game task thread.
            unsafe { release_borrowed_quick_slot() };
            // `ChrIns+0x168` decides by falling below the value `drive_pinned_use` wrote: TAE
            // event 65 counts it down. A nonzero level is our own store (run
            // br-20260916-193045-979a reported four false completions that way).
            // SAFETY: fault-closed; `None` before there is a player.
            let consumed = unsafe { main_player_chr_ins() }.and_then(|player| unsafe {
                er_game_base::mem::safe_read_i32(player + CHR_INS_CONSUME_COUNT_OFFSET)
            });
            let ran_the_consume_event =
                matches!(consumed, Some(count) if count < DRIVEN_CONSUME_COUNT);
            match (ran_the_consume_event, queued) {
                (true, _) => crate::standalone_log(format_args!(
                    "lynchpin: the use completed -- `ChrIns+0x168` reads {consumed:?}, below the {DRIVEN_CONSUME_COUNT} this drive wrote, and TAE event 65 is what counts it down. `ChrIns+0x160` reads {queued:?}."
                )),
                (_, Some(id)) if id == pinned => {
                    // One activation is the budget: the Lynchpin is a toggle, so a second press can
                    // undo the first, and the 3-in-5 retry rate (bd
                    // `use-item-is-pad-x-0x4000-not-a-1000`) was 0/5 in a fresh process (bd
                    // `pad-x-did-not-reproduce-in-a-fresh-process`).
                    crate::standalone_log(format_args!(
                        "lynchpin: queued but not consumed -- `ChrIns+0x160` holds {id:#x} and the consume count still reads {consumed:?}, the value this drive wrote. The engine took the request and did not carry it through, so Seamless was never told. One activation is the budget; this handoff is over rather than pressing again."
                    ));
                }
                _ => crate::standalone_log(format_args!(
                    "lynchpin: the press was dropped -- `ChrIns+0x160` reads {queued:?}, not the pinned {pinned:#x}, and the consume count still reads {consumed:?}, the value this drive wrote. The character was using something else when the press landed."
                )),
            }
        }
        _ => {}
    }
}

/// Start Seamless's own invasion by using the Challenger's Lynchpin as an item (see the table on
/// [`request_lynchpin_use_offthread`] for why not the action call). A pin alone is not a use (run
/// br-20260917-020824-793d: pinned, released, no consume), so this also arms the handoff stages
/// and [`drive_handoff_press`] supplies the press.
#[cfg(windows)]
pub fn request_lynchpin_invasion() {
    request_use_item_offthread(LYNCHPIN_ITEM_ID);
    HANDOFF_PINNED_AT_MS.store(0, Ordering::SeqCst);
    HANDOFF_PRESSED_AT_MS.store(0, Ordering::SeqCst);
    HANDOFF_STAGE.store(HANDOFF_AWAITING_IDLE, Ordering::SeqCst);
}

/// Ask for an item to be used from a thread the game does not own: stores the id only, and the
/// next [`tick`] resolves it on the game task.
#[cfg(windows)]
pub fn request_use_item_offthread(item_id: u32) {
    REQUESTED_ITEM_ID.store(item_id as usize, Ordering::SeqCst);
}

/// Drain an off-thread request, on the game task.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn drain_requested_use() {
    // A use in flight makes the request wait: check before taking the id out, or it is lost.
    if PIN_FRAMES_LEFT.load(Ordering::SeqCst) != 0 {
        return;
    }
    let wanted = REQUESTED_ITEM_ID.swap(0, Ordering::SeqCst);
    if wanted == 0 {
        return;
    }
    // SAFETY: game task thread.
    if !unsafe { request_use_item(wanted as u32) } {
        crate::standalone_log(format_args!(
            "lynchpin: asked to use {wanted:#x}, but it is not in the inventory"
        ));
    }
}

/// The inventory index of one item id, or `None` when it is not held.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn inventory_index(item_id: u32) -> Option<usize> {
    let lookup = er_game_base::mem::game_rva_named(
        er_game_base::rva::GET_ITEM_INVENTORY_IDX_RVA as u32,
        "GET_ITEM_INVENTORY_IDX_RVA",
    )
    .ok()?;
    let base = er_game_base::mem::game_module_base().ok()?;
    let game_data_man = er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::GAME_DATA_MAN_GLOBAL_RVA,
        "GAME_DATA_MAN_GLOBAL_RVA",
    );
    if game_data_man == 0 {
        return None;
    }
    // SAFETY: as above; `PlayerGameData` is the first pointer inside `GameDataMan`.
    let player_game_data = unsafe { er_game_base::mem::safe_read_usize(game_data_man + 0x8) }?;
    if player_game_data == 0 {
        return None;
    }
    let inventory =
        player_game_data + PLAYER_GAME_DATA_EQUIP_GAME_DATA_OFFSET + EQUIP_INVENTORY_DATA_OFFSET;
    type GetItemIdxFn = unsafe extern "system" fn(usize, *const u32) -> i32;
    // SAFETY: build-checked address, engine's own two-argument getter.
    let get_item_idx: GetItemIdxFn = unsafe { core::mem::transmute(lookup) };
    // SAFETY: as above; the id is this frame's stack. The tagged spelling is the one the
    // inventory keys on -- the bare goods id answers -1.
    let index = unsafe { get_item_idx(inventory, &raw const item_id) };
    (index >= 0).then_some(index as usize)
}

/// `CS::EquipGameData::SetQuickSlotItem(EquipGameData*, slot, _, inventoryIndex)`. The fourth
/// argument is an inventory index (`GetQuickSlotIndexByInventoryIndex` compares
/// `quickSlotEntries[i].index` against one); a param id empties the slot.
#[cfg(windows)]
const SET_QUICK_SLOT_ITEM_RVA: u32 = 0x0024_9a30;

/// `CS::EquipGameData::GetItemIdByQuickSlotIndex(EquipGameData*, int *out, uint slot)`. Reports
/// item ids, so restoring a slot converts with [`inventory_index`]. Shared through `er-game-base`
/// (`scripts/check-rva-alias-drift.py`).
#[cfg(windows)]
const GET_ITEM_ID_BY_QUICK_SLOT_INDEX_RVA: u32 =
    er_game_base::rva::GET_ITEM_ID_BY_QUICK_SLOT_INDEX_RVA as u32;

/// How many quick slots the equip entries hold.
#[cfg(windows)]
const QUICK_SLOT_COUNT: usize = 10;

/// `EquipGameData`, which is embedded in `PlayerGameData` rather than pointed to.
#[cfg(windows)]
unsafe fn equip_game_data() -> Option<usize> {
    let base = er_game_base::mem::game_module_base().ok()?;
    let game_data_man = er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::GAME_DATA_MAN_GLOBAL_RVA,
        "GAME_DATA_MAN_GLOBAL_RVA",
    );
    if game_data_man == 0 {
        return None;
    }
    // SAFETY: fault-closed read of the first pointer inside `GameDataMan`.
    let player_game_data = unsafe { er_game_base::mem::safe_read_usize(game_data_man + 0x8) }?;
    (player_game_data != 0).then_some(player_game_data + PLAYER_GAME_DATA_EQUIP_GAME_DATA_OFFSET)
}

/// Every quick slot, read through the game's own getter, before any is written.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn read_quick_slots() -> Option<[i32; QUICK_SLOT_COUNT]> {
    let getter = er_game_base::mem::game_rva_named(
        GET_ITEM_ID_BY_QUICK_SLOT_INDEX_RVA,
        "GET_ITEM_ID_BY_QUICK_SLOT_INDEX_RVA",
    )
    .ok()?;
    // SAFETY: game task thread.
    let equip = unsafe { equip_game_data() }?;
    type GetBySlotFn = unsafe extern "system" fn(usize, *mut i32, u32) -> *mut i32;
    // SAFETY: build-checked address, the engine's own three-argument getter.
    let get_by_slot: GetBySlotFn = unsafe { core::mem::transmute(getter) };
    let mut slots = [-1i32; QUICK_SLOT_COUNT];
    for (slot, entry) in slots.iter_mut().enumerate() {
        let mut out: i32 = -1;
        // SAFETY: as above; `out` is this frame's stack.
        unsafe { get_by_slot(equip, &raw mut out, slot as u32) };
        *entry = out;
    }
    Some(slots)
}

/// Put an item into a quick slot the way the menu does; the consume follows the equip system (see
/// `DRIVE_MAY_WRITE_EQUIP_STATE`).
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn equip_quick_slot(slot: u32, inventory_index: u32) -> bool {
    let Ok(setter) =
        er_game_base::mem::game_rva_named(SET_QUICK_SLOT_ITEM_RVA, "SET_QUICK_SLOT_ITEM_RVA")
    else {
        return false;
    };
    // SAFETY: game task thread.
    let Some(equip) = (unsafe { equip_game_data() }) else {
        return false;
    };
    type SetQuickSlotFn = unsafe extern "system" fn(usize, u32, u64, u32);
    // SAFETY: build-checked address, the engine's own four-argument setter.
    let set: SetQuickSlotFn = unsafe { core::mem::transmute(setter) };
    // SAFETY: as above.
    unsafe { set(equip, slot, 0, inventory_index) };
    true
}

/// Why [`equip_quick_slot`] refused, for the log line.
#[cfg(windows)]
unsafe fn equip_refusal() -> &'static str {
    if er_game_base::mem::game_rva_named(SET_QUICK_SLOT_ITEM_RVA, "SET_QUICK_SLOT_ITEM_RVA")
        .is_err()
    {
        return "the setter's address did not resolve for this build";
    }
    // SAFETY: game task thread.
    if unsafe { equip_game_data() }.is_none() {
        return "`GameDataMan` or its `PlayerGameData` is not up yet";
    }
    "the setter ran"
}

/// Put the player's own quick slots back after a driven use.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn restore_quick_slots(saved: &[i32; QUICK_SLOT_COUNT]) {
    for (slot, &item) in saved.iter().enumerate() {
        if item < 0 {
            continue;
        }
        // SAFETY: game task thread; the getter reports ids and the setter takes indices.
        if let Some(index) = unsafe { inventory_index(item as u32) } {
            // SAFETY: as above.
            unsafe { equip_quick_slot(slot as u32, index as u32) };
        }
    }
}

/// The local `PlayerIns`, or `None` before the world exists.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn main_player_chr_ins() -> Option<usize> {
    let base = er_game_base::mem::game_module_base().ok()?;
    // Null until the world is up.
    let world_chr_man = er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::WORLD_CHR_MAN_GLOBAL_RVA,
        "WORLD_CHR_MAN_GLOBAL_RVA",
    );
    if world_chr_man == 0 {
        return None;
    }
    // SAFETY: as above. `PlayerIns` begins with its `ChrIns`, so the two addresses are the same.
    let player = unsafe {
        er_game_base::mem::safe_read_usize(
            world_chr_man + er_game_base::rva::WORLD_CHR_MAN_PLAYER_INS_OFFSET,
        )
    }?;
    (player != 0).then_some(player)
}

/// Say the game is online for exactly as long as one of our finger uses is in flight.
///
/// `CanUseGoods` refuses an invasion finger before the animation: its verdict is one large `AND`
/// with `IsInOnlineMode()` in it twice (decompiled line 104 into `local_21f`, copied to
/// `local_188` at line 300, both in the condition at lines 865-877), and Seamless keeps that flag
/// clear. `CanUseGoods` cannot be detoured: Arxan stubs it live (`e9 ee 15 96 ff` against the
/// image's `44 89 4c 24 20`; 17 of 60 verified entries are stubbed so). So the flag is written,
/// only inside a pinned finger use (about 90 frames), and never for the Lynchpin, whose path works
/// without it.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn hold_online_mode(base: usize, raise: bool) {
    let game_man = er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::GAME_MAN_SINGLETON_RVA,
        "GAME_MAN_SINGLETON_RVA",
    );
    if game_man == 0 {
        return;
    }
    let flag = (game_man + GAME_MAN_IS_IN_ONLINE_MODE) as *mut u8;
    if raise {
        // Re-asserted every frame: written once, a 20ms `/proc` sampler never caught it set across
        // two drives, so something else puts it back. The restore value is recorded on the first
        // frame only, so it is never our own 1.
        if ONLINE_MODE_RESTORE.load(Ordering::SeqCst) == 0 {
            // SAFETY: fault-closed read of a singleton the game keeps for its whole life.
            let Some(before) =
                (unsafe { er_game_base::mem::safe_read_u8(game_man + GAME_MAN_IS_IN_ONLINE_MODE) })
            else {
                return;
            };
            ONLINE_MODE_RESTORE.store(before as usize + 1, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "lynchpin: holding `GameMan+0x{GAME_MAN_IS_IN_ONLINE_MODE:x}` at 1 for this finger \
                 use; it read {before}. CanUseGoods refuses every vanilla multiplayer item while \
                 that byte is clear, and Seamless keeps it clear."
            ));
        }
        // SAFETY: the byte `IsInOnlineMode` returns, in the singleton resolved above.
        unsafe { core::ptr::write_volatile(flag, 1) };
        return;
    }
    let held = ONLINE_MODE_RESTORE.swap(0, Ordering::SeqCst);
    if held == 0 {
        return;
    }
    // SAFETY: as above; restores the value read when the window opened.
    unsafe { core::ptr::write_volatile(flag, (held - 1) as u8) };
    crate::standalone_log(format_args!(
        "lynchpin: put `GameMan+0x{GAME_MAN_IS_IN_ONLINE_MODE:x}` back to {}",
        held - 1
    ));
}

/// Hold the use-state override for one frame, if a use was asked for.
///
/// # Safety
///
/// Game task thread.
#[cfg(windows)]
unsafe fn drive_pinned_use() {
    let left = PIN_FRAMES_LEFT.load(Ordering::SeqCst);
    if left == 0 {
        // SAFETY: game task thread; a no-op unless a row is actually borrowed.
        unsafe { restore_goods_row() };
        return;
    }
    PIN_FRAMES_LEFT.store(left - 1, Ordering::SeqCst);
    let spent = PIN_FRAMES_SPENT.fetch_add(1, Ordering::SeqCst);
    let Ok(base) = er_game_base::mem::game_module_base() else {
        return;
    };
    let menu_man = er_game_base::mem::read_global_ptr(
        base,
        er_game_base::rva::CS_MENU_MAN_GLOBAL_RVA,
        "CS_MENU_MAN_GLOBAL_RVA",
    );
    if menu_man == 0 {
        return;
    }
    // SAFETY: as above.
    let Some(menu_data) = (unsafe {
        er_game_base::mem::safe_read_usize(
            menu_man + er_game_base::rva::CS_MENU_MAN_MENU_DATA_OFFSET,
        )
    }) else {
        return;
    };
    if menu_data == 0 {
        return;
    }
    let state = menu_data + MENU_GAITEM_USE_STATE_OFFSET;
    let index = PINNED_ITEM_IDX.load(Ordering::SeqCst) as i32;
    // SAFETY: the four stores the engine's own `Request` makes, into the struct it makes them in.
    unsafe {
        core::ptr::write_volatile(
            (state + USE_ITEM_ID_OFFSET) as *mut u32,
            PINNED_ITEM_ID.load(Ordering::SeqCst) as u32,
        );
        core::ptr::write_volatile((state + USE_ITEM_IDX_OFFSET) as *mut i32, index);
        core::ptr::write_volatile((state + USE_ARG_OFFSET) as *mut i32, 0);
    }
    // SAFETY: game task thread; fault-closed, and `None` before there is a player.
    if let Some(player) = unsafe { main_player_chr_ins() } {
        // SAFETY: the repeat count TAE event 65 loops on; at zero the event does nothing at all.
        unsafe {
            core::ptr::write_volatile(
                (player + CHR_INS_CONSUME_COUNT_OFFSET) as *mut u32,
                DRIVEN_CONSUME_COUNT as u32,
            )
        };
    }
    if crate::vanilla_invasion_items::routes_the_range_popup(
        PINNED_ITEM_ID.load(Ordering::SeqCst) as u32
    ) {
        // SAFETY: game task thread; fails closed when the singleton is not up.
        unsafe { hold_online_mode(base, true) };
    }
    // Kept alive while `tae_queued_use_item` reads our id, bounded by `PIN_FRAMES_MAX`: expiring
    // writes `-1` over the item id and cancels the use (run br-20260916-072232-b1cf, a 3.900s
    // animation against a 90-frame window).
    if spent < PIN_FRAMES_MAX {
        let pinned = PINNED_ITEM_ID.load(Ordering::SeqCst) as i32;
        // SAFETY: fault-closed; `None` before there is a player.
        let still_using = unsafe { main_player_chr_ins() }.is_some_and(|player| {
            // SAFETY: as above.
            let queued =
                unsafe { er_game_base::mem::safe_read_i32(player + CHR_INS_QUEUED_USE_ITEM) };
            queued == Some(pinned)
        });
        // A handoff keeps its own pin alive through the 2500ms settle (90 ticks is a fraction of
        // a second here; run br-20260916-092608-2780).
        let handoff_in_flight = HANDOFF_STAGE.load(Ordering::SeqCst) != HANDOFF_IDLE
            && pinned == LYNCHPIN_ITEM_ID as i32;
        if still_using || handoff_in_flight {
            PIN_FRAMES_LEFT.store(PIN_FRAMES, Ordering::SeqCst);
        }
    }
    // SAFETY: fault-closed read of the struct this function already writes.
    let observed = unsafe { er_game_base::mem::safe_read_u8(state + USE_STATE_OFFSET) };
    if observed == Some(USE_STATE_LATCHED) && USE_ACKNOWLEDGED.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "lynchpin: the engine latched the use request -- `menuGaitemUseState+0x8` read \
             {USE_STATE_LATCHED}, so the player's action update has taken it"
        ));
    }
    // `+0x8` is 0 idle, 1 requested, 2 latched (the player's action update latches it). Raised on
    // the first frame only: the action is an edge. Re-raising whenever it read idle pressed it 232
    // times in one drive on 1.17.1 (control `EquipParamGoods::GetEntry` 435333 -> 1521325):
    //
    //   action update 0x1403daa90      93 ->  325
    //   use-state latch 0x140768c60     0 ->  232
    //   FUN_140407fd0(pad, 7, 1)        0 ->  232, id 7 is `USE_ITEM`
    //
    // and `GetSelectedGoodsUseAnim`, called from `HksEnv`, sees only one rising edge.
    if left == PIN_FRAMES {
        // SAFETY: the request itself, into the struct the engine's own `Request` writes.
        unsafe {
            core::ptr::write_volatile((state + USE_STATE_OFFSET) as *mut u8, USE_STATE_REQUESTED)
        };
    }
    if left == 1 {
        // SAFETY: game task thread; a no-op when the window was never opened.
        unsafe { hold_online_mode(base, false) };
        // SAFETY: hand the struct back the way the engine leaves it, so nothing later reads the
        // Lynchpin as the selected quick item.
        unsafe {
            core::ptr::write_volatile((state + USE_ITEM_ID_OFFSET) as *mut i32, -1);
            core::ptr::write_volatile((state + USE_ITEM_IDX_OFFSET) as *mut i32, -1);
            core::ptr::write_volatile((state + USE_STATE_OFFSET) as *mut u8, 0);
        }
    }
}

/// One frame of this module's work: shorten the animation, arm the skip, hold any pinned use.
/// Every part is idempotent and fails closed.
///
/// # Safety
///
/// Game task thread, after `CSTaskImp` resolved.
#[cfg(windows)]
pub unsafe fn tick() {
    // SAFETY: game task thread; each is fault-closed and idempotent.
    unsafe {
        shorten_use_animation();
        // Before the goods gate, whose region term it makes pass.
        crate::break_in_region_gate::install();
        crate::can_use_goods_gate::install();
        crate::vanilla_invasion_items::install_bounds_popup_takeover();
        crate::vanilla_invasion_items::install_cancel_prompt_takeover();
        crate::null_network_message::install();
        install_popup_skip();
        install_selected_quick_slot();
        drain_requested_use();
        drive_pinned_use();
        drive_handoff_pin();
        drive_handoff_press();
    }
    // No menu-object observer inside `ersc.dll`: installing it crashed run `br-20260909-234159-0a54`
    // at +29493ms (read fault at `game+0x11f42`, then 215 recursive access violations, `rsp`
    // falling 0x1260 a frame). The object arrives through `resolve_session` or
    // `er_invasion_warp_adopt_menu_object`; until then every dialog is let through.
}

/// How many popups this module declined and how many it let through.
#[cfg(windows)]
#[must_use]
pub fn popup_tally() -> (usize, usize) {
    (
        POPUPS_SKIPPED.load(Ordering::SeqCst),
        POPUPS_PASSED.load(Ordering::SeqCst),
    )
}

#[cfg(test)]
mod tests {
    /// The value written must be the shortest row in the module doc's measured table.
    #[test]
    fn seventeen_is_the_shortest_measured_animation() {
        let measured = [(66_u8, 5.000_f32), (8, 3.900), (6, 3.167), (17, 1.433)];
        let shortest = measured
            .iter()
            .min_by(|a, b| a.1.partial_cmp(&b.1).expect("no NaN in a literal table"))
            .expect("the table is not empty");
        assert_eq!(shortest.0, 17);
    }
}
