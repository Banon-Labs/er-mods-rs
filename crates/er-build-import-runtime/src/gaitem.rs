//! `CS::GaitemLookupResult` -- the record every question about a live item instance goes through.
//!
//! Twenty bytes, and the ash-of-war answer depends on the last field, `itemId` at `+0x10`:
//! `GaitemLookupResult::canGemBeChanged` (0x1406754b0, via `GetGemGaitemHandleFromWeapon`) decides
//! whether the weapon takes a gem, and `GetSwordArtsParamIdForWeapon` maps it to an
//! `EquipParamWeapon` row whose `swordArtsParamId` is the default skill.
//!
//! A sixteen-byte buffer hands the engine four bytes of stack as the item id. Zero passes both
//! validity tests (`itemId & 0xF0000000 == 0`, `itemId & 0x0FFFFFFF != 0x0FFFFFFF`) and names
//! `EquipParamWeapon` **row 0**, unarmed, so every slot reports one skill (measured 2026-08-23:
//! eight armaments, one answer, `SwordArtsParam` 503 "Kick"). Hence one declaration with its size
//! and offset asserted.
//!
//! [`GaitemLookupResult::from_handle`] calls the engine's constructor, whose initial state is
//! `gaItemIns = nullptr; itemId = -1`: `-1` is the sentinel both readers test, where zero would
//! name a row.

use er_game_base::rva::{
    GET_SWORD_ARTS_PARAM_FOR_WEAPON_RVA as GET_SWORD_ARTS_PARAM_FOR_WEAPON,
    GET_WEAPON_GAITEM_HANDLE_BY_SLOT_RVA as GET_WEAPON_GAITEM_HANDLE_BY_SLOT,
};

/// `CS::GaitemLookupResult::GaitemLookupResult(GaitemLookupResult *out, uint *gaItemHandle)`.
///
/// Eleven instructions: `out->gaItemHandle = *handle`, `out->gaItemIns = nullptr`,
/// `out->itemId = -1`, then `GetGaitemInsByHandle(out, handle)`.
///
/// It takes no reference: `~GaitemLookupResult` (0x140673a30) is a single `RET`, so a record may
/// be dropped (unlike the `GaItemHandle` `grant` mints).
const GAITEM_LOOKUP_RESULT_CTOR_RVA: usize = 0x6739c0;

type LookupCtorFn = unsafe extern "system" fn(*mut GaitemLookupResult, *mut u32);
type GaitemHandleBySlotFn = unsafe extern "system" fn(usize, *mut u32, i32) -> *mut u32;
type SwordArtsForWeaponFn =
    unsafe extern "system" fn(*mut GaitemLookupResult, *mut SwordArtsParamLookupResult);

/// The engine's `GaitemLookupResult`: a handle, the instance it resolves to, and the
/// category-tagged item id that instance holds.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GaitemLookupResult {
    /// `+0x00` -- the handle the record was built from.
    pub handle: u32,
    /// `+0x04` -- unread; present so the later offsets are real.
    _unknown_04: u32,
    /// `+0x08` -- `CSGaitemIns*`. Zero means the handle named nothing.
    pub instance: u64,
    /// `+0x10` -- the category-tagged item id, or `u32::MAX` when the lookup found nothing.
    pub item_id: u32,
}

// `itemId` is the last field at +0x10, and our record is at least as long as the one the engine
// writes.
const _: () = assert!(core::mem::offset_of!(GaitemLookupResult, instance) == 0x08);
const _: () = assert!(core::mem::offset_of!(GaitemLookupResult, item_id) == 0x10);
const _: () = assert!(core::mem::size_of::<GaitemLookupResult>() >= 0x14);

/// The engine's `SwordArtsParamLookupResult`: a row id and the row itself.
///
/// Sixteen bytes with the row pointer at `+0x08`, typed rather than four `u32`s.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SwordArtsParamLookupResult {
    param_id: u32,
    _pad_04: u32,
    param_row: u64,
}

const _: () = assert!(core::mem::size_of::<SwordArtsParamLookupResult>() == 0x10);
const _: () = assert!(core::mem::offset_of!(SwordArtsParamLookupResult, param_row) == 0x08);

impl GaitemLookupResult {
    /// Resolve `handle` into a record, or `None` when it names no live instance.
    ///
    /// # Safety
    ///
    /// Game thread; `module_base` the loaded image base.
    pub unsafe fn from_handle(module_base: usize, handle: u32) -> Option<Self> {
        if handle == 0 || handle == u32::MAX {
            return None;
        }
        // `crate::native::resolve` refuses this 2.7.2.0 RVA on any other build; `None` means
        // unresolvable.
        let ctor = crate::native::resolve(
            module_base,
            GAITEM_LOOKUP_RESULT_CTOR_RVA,
            "GaitemLookupResult constructor",
        )?;
        // Safety: resolved for the running build immediately above.
        let ctor: LookupCtorFn = unsafe { core::mem::transmute(ctor) };
        // The constructor reads the handle through a pointer. Fields are named rather than zeroed
        // wholesale so a new field must be given a value.
        let mut handle = handle;
        let mut record = Self {
            handle: 0,
            _unknown_04: 0,
            instance: 0,
            item_id: u32::MAX,
        };
        // Safety: both destinations are ours and outlive the call, and the record is the length
        // the engine writes (asserted above).
        unsafe { ctor(&raw mut record, &raw mut handle) };
        (record.instance != 0).then_some(record)
    }

    /// The `SwordArtsParam` row this instance actually carries, gem included.
    ///
    /// `GetSwordArtsParamForWeapon` reads `EquipParamWeapon.swordArtsParamId`, then overrides it
    /// from the gem in slot 0 only when `EquipParamWeapon::canGemBeChanged` allows. So `Some` is
    /// the weapon's skill, not its gem: a unique armament reports its built-in skill.
    ///
    /// # Safety
    ///
    /// Game thread; `module_base` the loaded image base and this record freshly resolved.
    pub unsafe fn sword_arts_id(&mut self, module_base: usize) -> Option<u32> {
        // `None` means the skill is unknown.
        let arts_for_weapon = crate::native::resolve(
            module_base,
            GET_SWORD_ARTS_PARAM_FOR_WEAPON,
            "GetSwordArtsParamForWeapon",
        )?;
        // Safety: resolved for the running build immediately above.
        let arts_for_weapon: SwordArtsForWeaponFn =
            unsafe { core::mem::transmute(arts_for_weapon) };
        let mut arts = SwordArtsParamLookupResult::default();
        // Safety: both records are ours and are the length the engine writes.
        unsafe { arts_for_weapon(&raw mut *self, &raw mut arts) };
        let param_id = arts.param_id;
        // Zero is `No Skill`, a real ash; only `u32::MAX` means the engine had nothing to say.
        (param_id != u32::MAX).then_some(param_id)
    }
}

/// `GaitemLookupResult::GetGemGaitemHandleFromWeapon` -- the handle of the gem mounted on this
/// armament, or zero when it has none.
///
///
/// Through the engine rather than walking `CSGemSlotTable`: it checks `canGemBeChanged` and the
/// instance pointer first.
const GET_GEM_HANDLE_FROM_WEAPON_RVA: usize = 0x675130;

type GemHandleFromWeaponFn =
    unsafe extern "system" fn(*mut GaitemLookupResult, *mut u32) -> *mut u32;

impl GaitemLookupResult {
    /// The `EquipParamGem` row of the gem mounted on this armament, or `None` for none.
    ///
    /// The gem's item id carries a category nibble; the row is its low 28 bits.
    ///
    /// # Safety
    ///
    /// Game thread; `module_base` the loaded image base, and `self` a record the engine filled.
    pub unsafe fn mounted_gem_row(&mut self, module_base: usize) -> Option<u32> {
        // `None` is "no gem".
        let from_weapon = crate::native::resolve(
            module_base,
            GET_GEM_HANDLE_FROM_WEAPON_RVA,
            "GaitemLookupResult::GetGemGaitemHandleFromWeapon",
        )?;
        // Safety: resolved for the running build immediately above.
        let from_weapon: GemHandleFromWeaponFn = unsafe { core::mem::transmute(from_weapon) };
        let mut handle = 0u32;
        // Safety: our own destination; the engine writes one `uint` and zeroes it when there is
        // no gem.
        unsafe { from_weapon(&raw mut *self, &raw mut handle) };
        if handle == 0 || handle == u32::MAX {
            return None;
        }
        // Safety: the handle is the engine's own.
        let gem = unsafe { GaitemLookupResult::from_handle(module_base, handle) }?;
        let row = gem.item_id & 0x0FFF_FFFF;
        (row != 0 && row != 0x0FFF_FFFF).then_some(row)
    }
}

/// The gaitem handle of the armament worn in `slot`, or `None` when the slot is empty.
///
/// The engine validates `(uint)(slot + 6) < 0x12` (`-6..=11`: six weapon positions, four ammo
/// positions and the negative active-hand selectors) and reads
/// `ChrAsm::GetEquipmentGaitemHandleBySlot`, a single `chrAsm->equipmentGaItemHandles[slot]`, the
/// numbering `GetParamIdInSlot` uses.
///
/// # Safety
///
/// Game thread; `module_base` the loaded image base and `player` a live `PlayerIns*`.
pub unsafe fn worn_weapon_handle(module_base: usize, player: usize, slot: i32) -> Option<u32> {
    // `None` is "the slot is empty".
    let handle_by_slot = crate::native::resolve(
        module_base,
        GET_WEAPON_GAITEM_HANDLE_BY_SLOT,
        "ChrAsm::GetEquipmentGaitemHandleBySlot",
    )?;
    // Safety: resolved for the running build immediately above.
    let handle_by_slot: GaitemHandleBySlotFn = unsafe { core::mem::transmute(handle_by_slot) };
    let mut handle = 0u32;
    // Safety: our own destination; the engine writes one `uint`, zeroed first when the slot is
    // out of its range.
    unsafe { handle_by_slot(player, &raw mut handle, slot) };
    (handle != 0 && handle != u32::MAX).then_some(handle)
}
