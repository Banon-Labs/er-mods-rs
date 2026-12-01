//! The two game functions this layer calls, and the field reads that decide when to call them.
//!
//! The two called functions are 2.7.2.0 rvas; `FUN_` names are 1.16.2 dump names unless labelled
//! 2.7.2.0.
//!
//! # Not `SpawnSummonBuddy`
//!
//! `CS::ChrSet::SpawnSummonBuddy` (1.16.2 `0x140492cb0`) takes the slot from the caller as a
//! `FieldInsHandle` and does
//!
//! ```text
//! uVar1 = HandleToIndex(&handle);
//! chrSetEntry = param_1->entries + (int)uVar1;      // no bound of any kind
//! if (chrSetEntry->chrIns != NULL) return chrSetEntry->chrIns;
//! ```
//!
//! -- an unchecked index into a heap array (which Seamless Co-op also lives in), returning another
//! character when the slot is taken.
//!
//! [`SPAWN_DYNAMIC_CHR_RVA`] is what `CSTalkDynamicChrCtrl`, the spawner behind dynamically placed
//! NPCs, calls. It forwards to `FUN_140492a90`, which opens `index = 6`, loops
//! `while (index < 0x14)` and takes the first entry whose `chrIns` is null, returning NULL when the
//! band is full. It also does the registration `SpawnSummonBuddy` skips: the `ChrSet` vtable slot,
//! the `eventEntityIdMap` insert (only for a nonzero entity id; ours is zero) and
//! `AddChrInsToGroupIdMap`. The loop consults no capacity, so [`spawn`] reads `chrInsCapacity` and
//! refuses when it does not cover the band.
//!
//! # The readiness predicates are field reads
//!
//! | native predicate | as read here |
//! |---|---|
//! | `chrSet->entries[slot].chrIns == returned` | a read, unchanged |
//! | `ChrIns::GetEneDat != NULL` | `3 <= *(i32*)(chrIns->chrRes + 0x40) < 6` |
//! | `FUN_1404ca4a0(eneDat) != NULL` | two loads and a `== 4` byte test |
//! | `chrModelIns`/`chrCtrl` non-null | [`Chr::chr_ctrl`] + [`Chr::real_manipulator`] |
//!
//! The last row is stronger than `chrCtrl` non-null: [`Chr::chr_ctrl`] proves `ChrCtrl.owner`
//! points back, and [`Chr::real_manipulator`] proves the `ComManipulator` the thunk forwards to
//! exists. `chrModelIns` is not read (its offset is unverified on 1.17).

use core::ffi::c_void;

use eldenring::cs::{ChrIns as CsChrIns, ChrSet, WorldChrMan};
use er_game_base::mem::{
    game_rva_named, is_heap_aligned_ptr, safe_read_i32, safe_read_u8, safe_read_usize,
};
use fromsoftware_shared::FromStatic;

use crate::possess::game::Chr;
use crate::possess::layout::{chr_ins, chr_res, chr_set, chr_spawn_request, file_cap};
use crate::spawn::readiness::Gate;
use crate::spawn::request::{SpawnRequest, SpawnSpec};

/// Compile-time cross-check against `fromsoftware-rs`, as in `crate::possess::game`.
const _: () = {
    assert!(core::mem::offset_of!(CsChrIns, chr_set_entry) == chr_ins::CHR_SET_ENTRY);
    // `chr_res` is private upstream; see `crate::possess::layout::chr_ins::CHR_RES`.
    assert!(core::mem::offset_of!(ChrSet<CsChrIns>, capacity) == chr_set::CAPACITY);
    assert!(core::mem::offset_of!(ChrSet<CsChrIns>, entries) == chr_set::ENTRIES);
    // The spawn entry hard-codes the buddy `ChrSet` as `RCX + 0x10f90`.
    assert!(core::mem::offset_of!(WorldChrMan, summon_buddy_chr_set) == 0x10f90);
};

/// `CS::WorldChrManImp::SpawnDynamicChr(WorldChrManImp*, ChrSpawnRequest*) -> ChrIns*`,
/// 2.7.2.0 RVA.
///
/// `FUN_140506f30` in the 1.16.2 dump (named here for what it does). Its whole body (`.pdata`
/// length `0x43`) is 2.7.2.0 `FUN_1404930d0(&this->buddyChrSet, request)` (1.16.2 `FUN_140492a90`)
/// then `chrIns->vft[0x610](chrIns, this->field_0x1e620)` on a non-null result, the post-spawn step
/// a direct inner call would skip. (`+0x1e610` before 2.7.2.0 inserted two qwords at
/// `WorldChrManImp+0x1e5f0`.)
///
/// The immediates `0x10f90` (buddy `ChrSet`) and the vtable call's argument, at `+0xd` and `+0x27`
/// on 2.7.2.0, separate it from its byte-for-byte twin `WorldChrManImp::CreatePlayer` on
/// `playerChrSet` `+0x10ee0`.
pub(crate) const SPAWN_DYNAMIC_CHR_RVA: u32 = 0x0050_7f80;

/// `CS::WorldChrManImp::RemoveChrIns(WorldChrManImp*, ChrIns*)`, 2.7.2.0 RVA.
///
/// The only despawn call. It hands the character to `CSDelayDeleteMan` and the game balances the
/// `EneDat` reference itself, as `SummonBuddyManager::RemoveChrIns` does; also calling the release
/// helper `FUN_1404cd870` would double-free.
///
/// It tries `debugChrSet`, `playerChrSet`, `replayGhostChrSet` and then `buddyChrSet`, nulling the
/// entry that holds the character; it clears `WorldChrManDbg+0xb8` when that names the character,
/// and removes it from the `+0x1e640..+0x1e648` vector (2.7.2.0; `+0x1e630..+0x1e638` before).
///
/// Ordering: the delayed delete runs `ChrCtrl::Unref`, which `DLPanic`s on a non-null
/// `ChrCtrl+0x3b0`, so this must follow the override clear; see
/// `crate::possess::teardown::Step`.
///
/// `.pdata` length `0x233`, opening `test rdx,rdx; jz` exactly as the 1.16.2 function does.
pub(crate) const REMOVE_CHR_INS_RVA: u32 = 0x0050_b5c0;

/// `ChrIns* SpawnDynamicChr(WorldChrManImp*, ChrSpawnRequest*)`.
type SpawnDynamicChrFn = unsafe extern "system" fn(*mut c_void, *const u8) -> usize;

/// `void RemoveChrIns(WorldChrManImp*, ChrIns*)`.
type RemoveChrInsFn = unsafe extern "system" fn(*mut c_void, usize);

/// A creature this mod created, and where in the roster it lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spawned {
    pub(crate) creature: Chr,
    /// Its index in the buddy `ChrSet`, from the `chrSetEntry` back-pointer and proved inside
    /// `BAND_FIRST..capacity`.
    pub(crate) slot: u32,
    /// `&entries[slot]`, cached for the liveness read.
    pub(crate) entry: usize,
}

/// The manager to call, and the capacity and entry array of the `ChrSet` it will walk, all from
/// one `WorldChrMan::instance()`.
fn buddy_roster() -> Result<(usize, u32, usize), String> {
    let Ok(world_chr_man) = (unsafe { WorldChrMan::instance() }) else {
        return Err("WorldChrMan is not up yet".to_owned());
    };
    let manager = core::ptr::from_ref(world_chr_man) as usize;
    let chr_set = core::ptr::from_ref(&world_chr_man.summon_buddy_chr_set) as usize;
    let Some(capacity) = (unsafe { safe_read_i32(chr_set + chr_set::CAPACITY) }) else {
        return Err("the buddy roster's capacity did not read".to_owned());
    };
    let Ok(capacity) = u32::try_from(capacity) else {
        return Err(format!(
            "the buddy roster reports a negative capacity ({capacity})"
        ));
    };
    // `FUN_140492a90` scans `entries[6..20)` without consulting the capacity.
    if capacity < chr_set::BAND_END {
        return Err(format!(
            "the buddy roster holds {capacity} slots and the game's own spawner scans up to {}, \
             so calling it would read past the end of that array -- refusing rather than \
             resizing, because Seamless Co-op lives in this same ChrSet",
            chr_set::BAND_END
        ));
    }
    let Some(entries) = (unsafe { safe_read_usize(chr_set + chr_set::ENTRIES) }) else {
        return Err("the buddy roster's entry array did not read".to_owned());
    };
    if !unsafe { is_heap_aligned_ptr(entries) } {
        return Err("the buddy roster's entry array is not a plausible pointer".to_owned());
    }
    Ok((manager, capacity, entries))
}

/// Create the creature `spec` describes, on the game thread.
///
/// A refusal has changed nothing; an `Ok` is a `ChrIns` this mod owns and must hand to
/// [`despawn`].
pub(crate) fn spawn(spec: &SpawnSpec) -> Result<Spawned, String> {
    let (world_chr_man, capacity, entries) = buddy_roster()?;
    let Some(mut request) = SpawnRequest::new(spec) else {
        return Err(format!(
            "chr_id {} cannot be spelled as c%04d, so there is no model name to ask for",
            spec.chr_id
        ));
    };
    // The name pointer points into the block itself, so it is bound here and checked unmoved.
    request.bind();
    let expected =
        request.as_ptr() as usize + chr_spawn_request::MODEL + chr_spawn_request::MODEL_BUFFER;
    if request.bound_name_pointer() != expected {
        return Err("the spawn request moved after its name pointer was bound".to_owned());
    }

    let Ok(address) = game_rva_named(SPAWN_DYNAMIC_CHR_RVA, "SPAWN_DYNAMIC_CHR_RVA") else {
        return Err(format!(
            "the spawn entry is a 2.7.2.0 address and the game is {} -- refusing rather than \
             calling whatever now occupies those bytes",
            er_game_base::game_build::describe_build()
        ));
    };
    // Safety: the address was resolved for the running build immediately above, and the signature
    // is the one the disassembly shows -- `MOV RDI,RCX; ADD RCX,0x10f90; CALL ...` with RDX passed
    // straight through, i.e. two pointer arguments in the Win64 order.
    let spawn_dynamic_chr: SpawnDynamicChrFn = unsafe { core::mem::transmute(address) };
    let returned = unsafe { spawn_dynamic_chr(world_chr_man as *mut c_void, request.as_ptr()) };
    // Nothing retains the block: `FUN_140492a90` formats the name into its own `DLAllocatedStr`
    // and `CreateCharacter` copies it into the `ChrInitData`, both before this call returns.
    // `request` is dead from here (no `drop`: it has no `Drop` impl).

    if returned == 0 {
        return Err(format!(
            "the game's own spawner found no free slot: it scans buddy roster entries {}..{} and \
             all of them are taken",
            chr_set::BAND_FIRST,
            chr_set::BAND_END
        ));
    }
    if !unsafe { is_heap_aligned_ptr(returned) } {
        // Not identifiable, so not removed.
        return Err(format!(
            "the spawn returned 0x{returned:x}, which is not a plausible ChrIns"
        ));
    }
    let creature = Chr::new(returned);

    match locate(creature, capacity, entries) {
        Ok((slot, entry)) => Ok(Spawned {
            creature,
            slot,
            entry,
        }),
        Err(reason) => {
            // Untracked, nothing would ever remove it.
            despawn(creature);
            Err(reason)
        }
    }
}

/// Find the roster slot a freshly created character occupies, and prove it is in bounds.
///
/// From the `chrSetEntry` back-pointer `CreateCharacter` stores. Bounds proof: inside the array, on
/// a stride boundary, and inside the band the game scans.
fn locate(creature: Chr, capacity: u32, entries: usize) -> Result<(u32, usize), String> {
    let Some(entry) = (unsafe { safe_read_usize(creature.address() + chr_ins::CHR_SET_ENTRY) })
    else {
        return Err("the spawned character's roster entry did not read".to_owned());
    };
    let Some(offset) = entry.checked_sub(entries) else {
        return Err("the spawned character's roster entry is below the entry array".to_owned());
    };
    if offset % chr_set::ENTRY_STRIDE != 0 {
        return Err(format!(
            "the spawned character's roster entry is {offset:#x} into the array, which is not a \
             multiple of the {:#x}-byte stride",
            chr_set::ENTRY_STRIDE
        ));
    }
    let Ok(slot) = u32::try_from(offset / chr_set::ENTRY_STRIDE) else {
        return Err("the spawned character's roster slot does not fit in a u32".to_owned());
    };
    // Against the band, which is stronger than the capacity: a slot outside 6..20 would mean the
    // model of `FUN_140492a90` is wrong.
    if !(chr_set::BAND_FIRST..chr_set::BAND_END).contains(&slot) {
        return Err(format!(
            "the spawned character landed in roster slot {slot}, outside the {}..{} band the \
             game's own spawner scans (the roster itself holds {capacity})",
            chr_set::BAND_FIRST,
            chr_set::BAND_END
        ));
    }
    if unsafe { safe_read_usize(entry + chr_set::ENTRY_CHR_INS) } != Some(creature.address()) {
        return Err(format!(
            "roster slot {slot} does not hold the character the spawn returned"
        ));
    }
    Ok((slot, entry))
}

/// Hand a creature this mod created back to the game.
///
/// Only ever for a creature this mod spawned, and only once. `RemoveChrIns` passes it to
/// `CSDelayDeleteMan`; calling it twice, or on a character the game already removed, queues a freed
/// `ChrIns` for a second destruction.
///
/// `ChrCtrl+0x3b0` must already be clear (see [`REMOVE_CHR_INS_RVA`]); the teardown ordering
/// enforces it.
pub(crate) fn despawn(creature: Chr) -> bool {
    let Ok(world_chr_man) = (unsafe { WorldChrMan::instance() }) else {
        return false;
    };
    let world_chr_man = core::ptr::from_ref(world_chr_man) as usize;
    let Ok(address) = game_rva_named(REMOVE_CHR_INS_RVA, "REMOVE_CHR_INS_RVA") else {
        return false;
    };
    // The callee dereferences it and calls a virtual.
    if unsafe { safe_read_usize(creature.address()) }.is_none() {
        return false;
    }
    // Safety: resolved for the running build above; the signature is from the disassembly, whose
    // first two instructions are `TEST RDX,RDX; JZ` -- the character in RDX, the manager in RCX.
    let remove: RemoveChrInsFn = unsafe { core::mem::transmute(address) };
    unsafe { remove(world_chr_man as *mut c_void, creature.address()) };
    true
}

/// Evaluate one readiness gate against live memory.
///
/// `caps` is `layout::ene_dat_cap_offsets` for the running build; `None` makes
/// [`Gate::AssetsResident`] undecidable, which [`crate::spawn::readiness::Readiness::observe`]
/// treats as a skip rather than a failure.
///
/// A read that did not work is `Some(false)` (not satisfied), not `None` (undecidable).
pub(crate) fn evaluate(
    spawned: &Spawned,
    caps: Option<(usize, usize)>,
    gate: Gate,
) -> Option<bool> {
    match gate {
        Gate::Registered => Some(
            unsafe { safe_read_usize(spawned.entry + chr_set::ENTRY_CHR_INS) }
                == Some(spawned.creature.address()),
        ),
        Gate::ChrResLoaded => Some(chr_res_loaded(spawned.creature)),
        Gate::AssetsResident => {
            let (primary, fallback) = caps?;
            Some(assets_resident(spawned.creature, primary, fallback))
        }
        // `real_manipulator` goes through `chr_ctrl`'s owner back-check.
        Gate::Drivable => Some(spawned.creature.real_manipulator().is_some()),
    }
}

/// `ChrIns::IsInLoadedState`, as the field read it is: `3 <= chrRes->step < 6`.
fn chr_res_loaded(creature: Chr) -> bool {
    let Some(chr_res) = (unsafe { safe_read_usize(creature.address() + chr_ins::CHR_RES) }) else {
        return false;
    };
    if !unsafe { is_heap_aligned_ptr(chr_res) } {
        return false;
    }
    unsafe { safe_read_i32(chr_res + chr_res::STEP) }
        .is_some_and(|step| (chr_res::STEP_LOADED_FIRST..chr_res::STEP_LOADED_END).contains(&step))
}

/// `FUN_1404ca4a0(GetEneDat(chrIns)) != NULL`, inlined as the four loads it is.
///
/// Null-checked here, but still ordered after [`Gate::ChrResLoaded`]: the game's own version does
/// not null-check its argument.
fn assets_resident(creature: Chr, primary: usize, fallback: usize) -> bool {
    let Some(chr_res) = (unsafe { safe_read_usize(creature.address() + chr_ins::CHR_RES) }) else {
        return false;
    };
    let Some(ene_dat) = (unsafe { safe_read_usize(chr_res + chr_res::ENE_DAT) }) else {
        return false;
    };
    if !unsafe { is_heap_aligned_ptr(ene_dat) } {
        return false;
    }
    // Primary, then fallback when null, as `FUN_1404ca4a0` does.
    for cap_offset in [primary, fallback] {
        let Some(cap) = (unsafe { safe_read_usize(ene_dat + cap_offset) }) else {
            continue;
        };
        if !unsafe { is_heap_aligned_ptr(cap) } {
            continue;
        }
        if unsafe { safe_read_u8(cap + file_cap::LOAD_STATE) } != Some(file_cap::LOADED) {
            // An unfinished cap is the answer; the game stops here too.
            return false;
        }
        return unsafe { safe_read_usize(cap + file_cap::FLVER_RES_CAP) }
            .is_some_and(|flver| flver != 0);
    }
    false
}
