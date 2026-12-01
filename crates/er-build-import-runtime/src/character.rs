//! Level, attributes, starting class and memorised spells.
//!
//! Everything here is read back after it is written: no number is derived from a call having been
//! made.

use er_build_import_core::BuildDoc;
use er_build_import_core::equip::EquipRef;
// Declared once in `er-game-base::rva`, shared with the exporter.
use er_game_base::rva::{
    GET_EQUIP_MAGIC_ID_RVA as GET_EQUIP_MAGIC_ID,
    GET_MAGIC_SLOTS_COUNT_RVA as GET_MAGIC_SLOTS_COUNT,
};
// For the layout pins below.
use eldenring::cs::PlayerGameData;

/// `GetMainPlayerStats(int out[10])`.
const GET_MAIN_PLAYER_STATS_RVA: usize = 0x789690;
/// `ApplyMainPlayerStats(const int in[10])` -- writes the fields **and** recomputes every derived
/// value (max HP/FP/stamina, attack rating, equip load, resistances, spell-slot count), which
/// writing the fields directly would leave stale.
const APPLY_MAIN_PLAYER_STATS_RVA: usize = 0x78a020;

/// `EquipMagicInSlot(emd, ChrAsmSlot slot, uint magicParamId) -> bool`.
const EQUIP_MAGIC_IN_SLOT_RVA: usize = 0x250490;

/// `EquipMagicData::entries`, an `EquipMagicItem[14]`.
///
/// The array bound, not the character's capacity. Both natives refuse `slot >= 0xe` themselves
/// (`GetEquipMagicId` returns -1, `EquipMagicInSlot` writes nothing), so the clear can safely cover
/// the whole array; see [`memorise_spells`] for why it must.
const MAGIC_SLOT_ENTRIES: usize = 14;

/// `EquipMagicItem::paramId` for a slot holding nothing.
///
/// The read-back value for an empty slot and the id that makes one: the writer finds no
/// `MAGIC_PARAM_ST` row for -1 and stores `{paramId: -1, charges: -1}`. The menu's own
/// `ChangeMagicEquipSlot` (`0x1407894f0`) passes `magicId = 0xffffffff` to this function for a
/// gaitem with no item id.
/// that to exactly this function.
const EMPTY_MAGIC_SLOT: i32 = -1;

/// `GameDataMan + 0x08 -> PlayerGameData*`. Witness in `storage::GAME_DATA_MAN_PLAYER_OFFSET`.
const GAME_DATA_MAN_PLAYER_OFFSET: usize = 0x08;
/// `EquipGameData::equipMagicData`, a pointer.
const EQUIP_GAME_DATA_MAGIC_OFFSET: usize = 0x280;
/// `PlayerGameData::level`.
const PGD_LEVEL: usize = 0x68;
/// `PlayerGameData::archetype`, one byte: the starting class.
const PGD_ARCHETYPE: usize = 0xbf;
/// `PlayerGameData` attribute offsets, in struct order.
const PGD_VIGOR: usize = 0x3c;
const PGD_MIND: usize = 0x40;
const PGD_ENDURANCE: usize = 0x44;
const PGD_STRENGTH: usize = 0x48;
const PGD_DEXTERITY: usize = 0x4c;
const PGD_INTELLIGENCE: usize = 0x50;
const PGD_FAITH: usize = 0x54;
const PGD_ARCANE: usize = 0x58;

// Pinned to the shared struct: `er-game-base::pgd` pins its own copy, and these literals are
// outside those pins. The write goes through the offset-free `ApplyMainPlayerStats` array API,
// but these offsets are the read-back that decides whether the import worked, so a drift would
// report a correct import as wrong. intelligence/faith/arcane are bracketed rather than witnessed
// on 1.17, so the likeliest to move.
const _: () = assert!(PGD_VIGOR == core::mem::offset_of!(PlayerGameData, vigor));
const _: () = assert!(PGD_MIND == core::mem::offset_of!(PlayerGameData, mind));
const _: () = assert!(PGD_ENDURANCE == core::mem::offset_of!(PlayerGameData, endurance));
const _: () = assert!(PGD_STRENGTH == core::mem::offset_of!(PlayerGameData, strength));
const _: () = assert!(PGD_DEXTERITY == core::mem::offset_of!(PlayerGameData, dexterity));
const _: () = assert!(PGD_INTELLIGENCE == core::mem::offset_of!(PlayerGameData, intelligence));
const _: () = assert!(PGD_FAITH == core::mem::offset_of!(PlayerGameData, faith));
const _: () = assert!(PGD_ARCANE == core::mem::offset_of!(PlayerGameData, arcane));
const _: () = assert!(PGD_LEVEL == core::mem::offset_of!(PlayerGameData, level));
const _: () = assert!(PGD_ARCHETYPE == core::mem::offset_of!(PlayerGameData, archetype));

/// The ten-int array `GetMainPlayerStats` fills and `ApplyMainPlayerStats` consumes.
///
/// **Endurance and mind are swapped relative to the on-screen order.** Index 2 is endurance
/// (`PGD+0x44`) and index 3 is mind (`PGD+0x40`), verified in both functions' disassembly.
const STAT_LEVEL: usize = 0;
const STAT_VIGOR: usize = 1;
const STAT_ENDURANCE: usize = 2;
const STAT_MIND: usize = 3;
const STAT_STRENGTH: usize = 4;
const STAT_DEXTERITY: usize = 5;
/// Index 6 is `baseDurability`, meaning unknown; it round-trips untouched.
const STAT_INTELLIGENCE: usize = 7;
const STAT_FAITH: usize = 8;
const STAT_ARCANE: usize = 9;

type GetStatsFn = unsafe extern "system" fn(*mut i32);
type ApplyStatsFn = unsafe extern "system" fn(*const i32);
type SlotsCountFn = unsafe extern "system" fn(usize, usize) -> u32;
type EquipMagicFn = unsafe extern "system" fn(usize, i32, u32) -> u8;
type MagicIdFn = unsafe extern "system" fn(usize, i32) -> i32;

/// What the level/attribute write achieved, read back from `PlayerGameData`.
#[derive(Debug, Default)]
pub struct StatsOutcome {
    /// Level before and after.
    pub level: (i32, i32),
    /// Attributes that still differ from the build after applying, as `(name, want, got)`.
    pub wrong: Vec<(&'static str, i32, i32)>,
}

impl StatsOutcome {
    /// Whether every attribute and the level match the build.
    pub fn is_correct(&self) -> bool {
        self.wrong.is_empty()
    }
}

/// The live `PlayerGameData*`, or `None`.
///
/// # Safety
///
/// Game thread only.
pub unsafe fn player_game_data() -> Option<usize> {
    use eldenring::cs::GameDataMan;
    use fromsoftware_shared::FromStatic;

    let gdm = GameDataMan::instance_ptr().ok()? as usize;
    if gdm == 0 {
        return None;
    }
    // Safety: one pointer read at the documented offset, checked for null.
    let pgd = unsafe { *((gdm + GAME_DATA_MAN_PLAYER_OFFSET) as *const usize) };
    (pgd != 0).then_some(pgd)
}

/// The archetype index for a class name, or `None` if unrecognised.
pub fn archetype_of(class_name: &str) -> Option<u8> {
    er_build_import_core::class::archetype_for_class(class_name)
}

/// Set the starting class.
///
/// Writes `PlayerGameData::archetype` directly, not the native class setter at `0x140788580`,
/// which re-runs character initialisation (resetting attributes, level and starting gear). Nothing
/// caches the archetype. Returns the value read back.
///
/// # Safety
///
/// Game thread, character loaded.
pub unsafe fn set_class(pgd: usize, class_name: &str) -> Option<(u8, u8)> {
    let wanted = archetype_of(class_name)?;
    // Safety: a one-byte write into live save data at a verified offset, then a read back.
    unsafe {
        *((pgd + PGD_ARCHETYPE) as *mut u8) = wanted;
        Some((wanted, *((pgd + PGD_ARCHETYPE) as *const u8)))
    }
}

/// Apply the build's level and attributes.
///
/// # Safety
///
/// Game thread, character in the world. `ApplyMainPlayerStats` `DLPanic`s on a null
/// `CSMenuMan`/`WorldChrMan` and skips the vitals recompute if `mainPlayerIns` is null.
pub unsafe fn apply_stats(module_base: usize, pgd: usize, doc: &BuildDoc) -> Option<StatsOutcome> {
    // `Option` rather than `StatsOutcome::default()`: an empty `wrong` list would read as correct
    // for stats that were never written.
    let [get, apply] = crate::native::resolve_all(
        module_base,
        [
            (GET_MAIN_PLAYER_STATS_RVA, "GetMainPlayerStats"),
            (APPLY_MAIN_PLAYER_STATS_RVA, "ApplyMainPlayerStats"),
        ],
    )
    .ok()?;
    // Safety: both addresses were resolved for the running build immediately above.
    let get: GetStatsFn = unsafe { core::mem::transmute(get) };
    // Safety: as above.
    let apply: ApplyStatsFn = unsafe { core::mem::transmute(apply) };

    let mut stats = [0i32; 10];
    // Safety: the engine fills exactly ten ints.
    unsafe { get(stats.as_mut_ptr()) };
    // Safety: reading the level field for the before/after report.
    let before = unsafe { *((pgd + PGD_LEVEL) as *const i32) };

    let want = |key: &str| doc.stats.get(key).copied().unwrap_or_default() as i32;
    // `rl` is the derived level: `fetch_inner` overwrites `doc.stats["rl"]` with
    // `sum(attributes) - 79`, so the level cannot contradict the attributes (a mismatch blanked
    // the character's Load Character row, since `er_save_loader::stats` could not locate it).
    stats[STAT_LEVEL] = want("rl");
    stats[STAT_VIGOR] = want("vig");
    stats[STAT_ENDURANCE] = want("vit"); // the planner calls Endurance "vit"
    stats[STAT_MIND] = want("mnd");
    stats[STAT_STRENGTH] = want("str");
    stats[STAT_DEXTERITY] = want("dex");
    stats[STAT_INTELLIGENCE] = want("int");
    stats[STAT_FAITH] = want("fth");
    stats[STAT_ARCANE] = want("arc");
    // index 6 (baseDurability) keeps whatever the getter returned.

    // Safety: the engine reads ten ints and recomputes everything derived from them.
    unsafe { apply(stats.as_ptr()) };

    // Read back from the struct, not from the array handed over.
    let mut outcome = StatsOutcome::default();
    // Safety: plain reads of live save data at verified offsets.
    let after = unsafe { *((pgd + PGD_LEVEL) as *const i32) };
    outcome.level = (before, after);
    let checks: [(&'static str, usize, i32); 9] = [
        ("level", PGD_LEVEL, want("rl")),
        ("vigor", PGD_VIGOR, want("vig")),
        ("mind", PGD_MIND, want("mnd")),
        ("endurance", PGD_ENDURANCE, want("vit")),
        ("strength", PGD_STRENGTH, want("str")),
        ("dexterity", PGD_DEXTERITY, want("dex")),
        ("intelligence", PGD_INTELLIGENCE, want("int")),
        ("faith", PGD_FAITH, want("fth")),
        ("arcane", PGD_ARCANE, want("arc")),
    ];
    for (name, offset, wanted) in checks {
        // Safety: as above.
        let got = unsafe { *((pgd + offset) as *const i32) };
        if got != wanted {
            outcome.wrong.push((name, wanted, got));
        }
    }
    Some(outcome)
}

/// What the spell pass achieved.
#[derive(Debug, Default)]
pub struct SpellOutcome {
    /// Memory slots the game says the character has.
    pub capacity: u32,
    /// Spells the build wants memorised.
    pub wanted: usize,
    /// Slots whose contents afterwards match the build.
    pub verified: usize,
    /// Spells dropped because the character has too few memory slots.
    pub over_capacity: usize,
    /// Memory slots emptied before the build's spells were written.
    pub cleared: usize,
    /// Whether the clear was skipped because the build named no spells, the only case where an
    /// unnamed spell is left in place.
    pub clear_declined: bool,
    /// Slots still holding something past the end of the build's list once the pass finished.
    ///
    /// Reads past the build's list: the defect a write-then-read of slots `0..n` cannot see.
    pub stale: usize,
    /// `(slot, expected, actual)` for the first few failures.
    pub mismatches: Vec<(i32, i32, i32)>,
}

/// Memorise the build's spells, in order, within the character's real slot count.
///
/// # Why the slots are emptied first
///
/// A build's spell list carries no positions (`export_doc.rs` gives memorised spells `order` only),
/// so a list of length `n` says slots `n..` hold nothing. Writing `0..n` alone merges into the
/// character instead (reported 2026-08-30).
///
/// # Why the clear empties slot 0 fourteen times
///
/// `EquipMagicInSlot` ends in `ValidateEquipMagicData` (`0x140251010`), which left-compacts the
/// array: each empty entry pulls the next non-empty one forward. So clearing `0..capacity` would
/// drag spells from `capacity..14` (left by a respec) into the build's slots, and a `0..14` sweep
/// skips entries. Clearing slot 0 repeatedly removes one entry per call. The fill afterwards leaves
/// no hole, so nothing moves.
///
/// # Empty list clears nothing
///
/// `spells` empty may mean no spells, no `spells` key (`#[serde(default)]` in
/// [`er_build_import_core::model::BuildDoc`]), or every spell unresolved; wiping on a guess is
/// destructive, so it is declined and reported.
///
/// # Safety
///
/// Game thread, character loaded, `egd` live.
pub unsafe fn memorise_spells(
    module_base: usize,
    egd: usize,
    spells: &[EquipRef],
) -> Option<SpellOutcome> {
    let mut outcome = SpellOutcome {
        wanted: spells.len(),
        ..SpellOutcome::default()
    };

    // Safety: one pointer read at the verified EquipGameData offset.
    let emd = unsafe { *((egd + EQUIP_GAME_DATA_MAGIC_OFFSET) as *const usize) };
    if emd == 0 {
        return Some(outcome);
    }

    // The three move together: without the capacity there is no bound to write within, without
    // the writer nothing is memorised, and without the read-back nothing is PROVEN memorised --
    // and this module's header says no number in it is derived from a call having been made.
    // `None` here is "the spell pass did not run", which the caller says out loud; a zeroed
    // outcome would read as "the game reports zero memory slots", which is a different claim.
    let [slots_count, equip, magic_id] = crate::native::resolve_all(
        module_base,
        [
            (
                GET_MAGIC_SLOTS_COUNT,
                "CS::EquipMagicData::GetMagicSlotsCount",
            ),
            (EQUIP_MAGIC_IN_SLOT_RVA, "EquipMagicInSlot"),
            (GET_EQUIP_MAGIC_ID, "GetEquipMagicId"),
        ],
    )
    .ok()?;
    // Safety: all three addresses were resolved for the running build immediately above.
    let slots_count: SlotsCountFn = unsafe { core::mem::transmute(slots_count) };
    // Safety: as above.
    let equip: EquipMagicFn = unsafe { core::mem::transmute(equip) };
    // Safety: as above.
    let magic_id: MagicIdFn = unsafe { core::mem::transmute(magic_id) };

    // Accounts for Memory Stones and talismans; the engine clamps it to 14.
    // Safety: null SpecialEffect means "derive it from the player", which the function handles.
    outcome.capacity = unsafe { slots_count(emd, 0) };

    // Empty the array, then fill it (see the doc comment).
    outcome.clear_declined = spells.is_empty();
    if !outcome.clear_declined {
        for _ in 0..MAGIC_SLOT_ENTRIES {
            // Safety: the read-back. Slot 0 is inside the fourteen-entry array.
            if unsafe { magic_id(emd, 0) } == EMPTY_MAGIC_SLOT {
                break;
            }
            // Safety: slot 0 is inside the array and the native bounds-checks it too. The id is the
            // one the menu's own handler passes to empty a slot.
            unsafe { equip(emd, 0, EMPTY_MAGIC_SLOT as u32) };
            outcome.cleared += 1;
        }
    }

    for (index, spell) in spells.iter().enumerate() {
        let Ok(slot) = i32::try_from(index) else {
            break;
        };
        if index >= outcome.capacity as usize {
            outcome.over_capacity += 1;
            continue;
        }
        // Safety: slot is within the reported capacity; the id is a MAGIC_PARAM row id.
        unsafe { equip(emd, slot, spell.param_id) };
        // Safety: the read-back.
        let actual = unsafe { magic_id(emd, slot) };
        let expected = spell.param_id as i32;
        if actual == expected {
            outcome.verified += 1;
        } else if outcome.mismatches.len() < 8 {
            outcome.mismatches.push((slot, expected, actual));
        }
    }

    // The tail is read too: the defect this pass closes lives in the slots it did not write.
    let occupied = spells.len().saturating_sub(outcome.over_capacity);
    for slot in occupied..MAGIC_SLOT_ENTRIES {
        let Ok(slot) = i32::try_from(slot) else {
            break;
        };
        // Safety: the read-back, within the array bound.
        if unsafe { magic_id(emd, slot) } != EMPTY_MAGIC_SLOT {
            outcome.stale += 1;
        }
    }

    Some(outcome)
}

/// `PlayerGameData::runeArcActive`.
const PGD_RUNE_ARC_ACTIVE: usize = 0xff;

/// Light the rune arc so an equipped great rune actually applies.
///
///
/// `CS::ChrIns::CanUseRuneArc` is `runeArcActive && IsHostLike(chrType)`, and
/// `ChrBigRuneSpEffectSlot::Update` applies the rune's SpEffects from there. Returns the value read
/// back.
///
/// # Safety
///
/// Game thread, character loaded.
pub unsafe fn activate_rune_arc() -> bool {
    let Some(pgd) = (unsafe { player_game_data() }) else {
        return false;
    };
    // Safety: one bool write into live save data at a verified offset, then a read back.
    unsafe {
        *((pgd + PGD_RUNE_ARC_ACTIVE) as *mut u8) = 1;
        *((pgd + PGD_RUNE_ARC_ACTIVE) as *const u8) != 0
    }
}
