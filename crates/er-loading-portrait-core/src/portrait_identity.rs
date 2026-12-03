//! Pure decision logic for the loading-screen portrait's character-identity semaphores.
//!
//! Nothing here reads game memory, so the rules that decide "is the portrait showing the right
//! character" are host-testable; callers pass in values they already read.

/// New-game / not-yet-resolved saved-map sentinel (`m10_01_00_00`). Excluded from every map
/// comparison so a transient `c30` during a loading screen cannot false-fire.
pub const DEFAULT_MAP_C30: i32 = 0x0a01_0000;

/// Lowest areaId seen on a real ER map. A packed `BlockId` is `{indexId, regionId, blockId,
/// areaId}` little-endian, so the areaId is the high byte of the dword.
pub const MAP_AREA_ID_MIN: u8 = 0x0a;
/// Highest areaId seen on a real ER map (DLC included).
pub const MAP_AREA_ID_MAX: u8 = 0x3d;

/// The areaId of a packed `BlockId` (its high byte).
#[must_use]
pub const fn packed_map_area_id(map: i32) -> u8 {
    ((map as u32) >> 24) as u8
}

/// True when `map` looks like a real packed `BlockId` worth comparing against another one.
///
/// The sign bit is only bit 7 of the areaId, so `map > 0` is no validity test. Every one of 726
/// active corpus slots has an areaId in `MAP_AREA_ID_MIN..=MAP_AREA_ID_MAX` (er-save-loader's
/// corpus test); random noise passes under 10% of the time.
#[must_use]
pub const fn packed_map_is_plausible(map: i32) -> bool {
    let area = packed_map_area_id(map);
    area >= MAP_AREA_ID_MIN && area <= MAP_AREA_ID_MAX && map != DEFAULT_MAP_C30
}

/// Whether the two map ids are comparable and disagree. Only a mismatch between two plausible
/// maps counts; an implausible value on either side means "no map evidence", never "mismatch".
#[must_use]
pub const fn packed_maps_disagree(ours: i32, live: i32) -> bool {
    packed_map_is_plausible(ours) && packed_map_is_plausible(live) && ours != live
}

/// Why a live `CS::ProfileSummary` record is, or is not, a character.
///
/// The in-game save picker writes its browse-row labels into these records
/// (`save_picker_write_row_records` zeroes each 0x2a0-byte record and copies the label into the
/// name field), so a record is not always a character. The stats panel draws nothing unless this
/// says `Character`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordCharacterVerdict {
    /// Name and level both present and self-consistent -- safe to render.
    Character,
    /// The name field is empty (or whitespace). A zeroed record reads exactly like this.
    EmptyName,
    /// `level <= 0`. Every record the picker stages is zeroed first, so no browse-row label passes.
    NoLevel,
    /// The name has the shape of a picker row label; catches a label written over a record that
    /// kept its level.
    PickerRowLabel,
    /// The map word is populated but not a packed `BlockId`. Zero and `DEFAULT_MAP_C30` (a new
    /// character) are legitimate states and are not refutations.
    ImplausibleMap,
}

impl RecordCharacterVerdict {
    /// True only for [`Self::Character`], so a caller can gate without matching every arm.
    #[must_use]
    pub const fn is_character(self) -> bool {
        matches!(self, Self::Character)
    }

    /// Short stable tag for logs and telemetry.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Character => "character",
            Self::EmptyName => "empty-name",
            Self::NoLevel => "no-level",
            Self::PickerRowLabel => "picker-row-label",
            Self::ImplausibleMap => "implausible-map",
        }
    }
}

/// Does this live `CS::ProfileSummary` record describe a real character?
///
/// `name` / `level` / `map` are the record's name field, `+0x24` level and `+0x30` packed map.
#[must_use]
pub fn profile_record_character_verdict(
    name: &str,
    level: i32,
    map: i32,
) -> RecordCharacterVerdict {
    if name.trim().is_empty() {
        return RecordCharacterVerdict::EmptyName;
    }
    if level <= 0 {
        return RecordCharacterVerdict::NoLevel;
    }
    if name_looks_like_picker_row_label(name) {
        return RecordCharacterVerdict::PickerRowLabel;
    }
    if map != 0 && map != DEFAULT_MAP_C30 && !packed_map_is_plausible(map) {
        return RecordCharacterVerdict::ImplausibleMap;
    }
    RecordCharacterVerdict::Character
}

/// True when `name` has the shape of one of the save picker's browse-row labels rather than a
/// character name.
///
/// Matches what `SavePickerModel::row_label_utf16` can produce: every control row is bracketed
/// (`[..] <dir>`, `[ new ]`, `[ root ]`, `[ .. up ]`, `[ SCROLL ^ ]`, `[ SCROLL v ]`, and the drive
/// strip's `[C:]`-style label), and every directory row ends in a separator (`dir_display_name`
/// appends `/`, or renders a drive root such as `Z:\`). A file row's bare filename is shaped like a
/// legal character name and is left to the level term. Shape-only, so this crate need not depend on
/// `er-save-picker-core`.
#[must_use]
pub fn name_looks_like_picker_row_label(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.starts_with('[') || trimmed.ends_with('/') || trimmed.ends_with('\\')
}

/// One live `CS::ProfileSummary` slot, as the scan reads it: the game's own occupancy byte
/// (`summary+0x8+slot`) and the three record fields [`profile_record_character_verdict`] judges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveRecordSample<'a> {
    /// `saveSlotsStates[slot] != 0` -- the game's answer to "does this slot produce a row".
    pub occupied: bool,
    /// The record's name field (`record+0x00`, UTF-16, decoded by the caller).
    pub name: &'a str,
    /// The record's Rune Level (`record+0x24`).
    pub level: i32,
    /// The record's packed saved map / `BlockId` (`record+0x30`).
    pub map: i32,
}

/// What one sweep of the live record table found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LiveRecordScan {
    /// Bit N = slot N is marked occupied while holding something that is not a character.
    pub orphaned_mask: u32,
    /// How many slots held a real character. Zero means unread or fully overwritten; only the
    /// caller knows whether the table was ever seen populated.
    pub characters: usize,
}

/// Sweep the live record table for slots marked occupied that hold something other than a
/// character: picker row labels left in the game's records after a picker exit failed to restore
/// them.
///
/// Occupancy keeps the mask a defect rather than a state: unused slots are zeroed records, and the
/// game produces no row for them (`FUN_140876a30` appends only where
/// `ProfileSummary::saveSlotsStates[slot]` is set).
///
/// `characters` is reported, not acted on. The table exists before
/// `CS::ProfileSummary::Deserialize` fills it, but "no character, so answer 0" would also blind
/// the oracle during the defect, when the picker has zeroed all ten records. The caller latches
/// "table was read" from `characters` instead.
///
/// Slots past `u32::BITS` are ignored; the table is ten.
#[must_use]
pub fn scan_live_records<'a>(
    records: impl IntoIterator<Item = LiveRecordSample<'a>>,
) -> LiveRecordScan {
    let mut scan = LiveRecordScan::default();
    for (index, sample) in records.into_iter().enumerate() {
        if index >= u32::BITS as usize {
            break;
        }
        let is_character =
            profile_record_character_verdict(sample.name, sample.level, sample.map).is_character();
        if is_character {
            scan.characters += 1;
        }
        if sample.occupied && !is_character {
            scan.orphaned_mask |= 1u32 << index;
        }
    }
    scan
}

/// What the published loading-screen portrait was compared against the character that loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishedIdentity {
    /// Nothing was published in this window — not a mismatch, just no evidence.
    NothingPublished,
    /// No load completed to compare against (no deserialize, no confirmed slot).
    NoLoadedSlot,
    /// Published portrait belongs to the slot that loaded.
    Match,
    /// Published portrait belongs to a different slot than the one that loaded.
    SlotMismatch { published: i32, loaded: i32 },
}

impl PublishedIdentity {
    /// True only for a genuine wrong-character publish, so callers can bump a fail counter
    /// without also counting "we had nothing to check".
    #[must_use]
    pub const fn is_mismatch(self) -> bool {
        matches!(self, Self::SlotMismatch { .. })
    }
}

/// Compare the published portrait's slot against the slot whose load actually completed.
///
/// `published_slot_tag` is the wire form stored in `LS_PORTRAIT_PUBLISHED_SLOT`: **slot + 1**, so
/// 0 means "never published". `loaded_slot` is `None` when no load has completed yet.
#[must_use]
pub fn published_identity_verdict(
    published_slot_tag: usize,
    loaded_slot: Option<i32>,
) -> PublishedIdentity {
    let Some(published) = published_slot_tag.checked_sub(1) else {
        return PublishedIdentity::NothingPublished;
    };
    let Some(loaded) = loaded_slot else {
        return PublishedIdentity::NoLoadedSlot;
    };
    let published = published as i32;
    if published == loaded {
        PublishedIdentity::Match
    } else {
        PublishedIdentity::SlotMismatch { published, loaded }
    }
}

/// The slot the portrait pipeline should target while a load is in flight, given the three
/// sources that can name it. Higher precedence first:
///
/// 1. `picker_slot` — the user's explicit on-screen pick.
/// 2. `request_slot` — `GameMan+0xb78`, the native load-request register; a load for it is in
///    flight, so a differing `save_slot` is stale.
/// 3. `save_slot` — `GameMan.save_slot` (ac0), which the game's selector and our `set_save_slot`
///    both write for unrelated reasons.
///
/// `None` when no source names a valid slot — callers must not collapse that to slot 0.
#[must_use]
pub fn portrait_target_slot_from_sources(
    picker_slot: Option<i32>,
    request_slot: Option<i32>,
    save_slot: Option<i32>,
    slot_count: i32,
) -> Option<i32> {
    portrait_target_slot_attributed(picker_slot, request_slot, save_slot, slot_count)
        .map(|(slot, _)| slot)
}

/// Which source named a portrait target, ordered weakest evidence first, so the window latch can
/// yield to stronger evidence.
///
/// The autoload's configured `slot=` is not a variant: it says what a config asked for, not what
/// the game is doing, and ranking it would let it commit a window against real registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PortraitSlotSource {
    /// `GameMan.save_slot` (ac0). Weakest: written for reasons unrelated to the question.
    SaveSlot,
    /// `GameMan+0xb78`, the native load-request register. A load for it is in flight, so
    /// `save_slot` is stale by definition.
    RequestSlot,
    /// The user's explicit on-screen pick. Nothing the game infers outranks it.
    UserPick,
}

impl PortraitSlotSource {
    /// Wire form for the `PORTRAIT_WINDOW_TARGET_SOURCE` atomic. `0` means "no latch"; the ranks
    /// are 1-based so the unset atomic cannot be mistaken for the weakest real source.
    #[must_use]
    pub const fn rank(self) -> usize {
        match self {
            Self::SaveSlot => 1,
            Self::RequestSlot => 2,
            Self::UserPick => 3,
        }
    }

    /// Inverse of [`Self::rank`]. `None` for `0` and for any value that is not a known rank.
    #[must_use]
    pub const fn from_rank(rank: usize) -> Option<Self> {
        match rank {
            1 => Some(Self::SaveSlot),
            2 => Some(Self::RequestSlot),
            3 => Some(Self::UserPick),
            _ => None,
        }
    }

    /// Short label for the debug/crash log lines.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SaveSlot => "ac0",
            Self::RequestSlot => "b78",
            Self::UserPick => "pick",
        }
    }
}

/// [`portrait_target_slot_from_sources`], keeping the source that won.
#[must_use]
pub fn portrait_target_slot_attributed(
    picker_slot: Option<i32>,
    request_slot: Option<i32>,
    save_slot: Option<i32>,
    slot_count: i32,
) -> Option<(i32, PortraitSlotSource)> {
    let valid = |s: Option<i32>| s.filter(|v| (0..slot_count).contains(v));
    valid(picker_slot)
        .map(|slot| (slot, PortraitSlotSource::UserPick))
        .or_else(|| valid(request_slot).map(|slot| (slot, PortraitSlotSource::RequestSlot)))
        .or_else(|| valid(save_slot).map(|slot| (slot, PortraitSlotSource::SaveSlot)))
}

/// Which source names the slot whose character the loading-screen stats panel describes. There is
/// no fallback variant: when no source names a slot, the panel draws nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsSlotSource {
    /// A System->Quit->Load switch selection, known at the confirm press -- before the deserialize
    /// flips `save_slot`, so it outranks everything the game infers.
    SwitchSelection(i32),
    /// This loading window's committed portrait target, i.e. the character on screen. Includes the
    /// user's boot pick, which reaches it through the window latch.
    PortraitWindow(i32),
    /// The slot this boot is configured to autoload, before anything has observed a load. Not a
    /// portrait source (a hint is not an observation), but for the panel it is the last named slot.
    ConfiguredAutoload(i32),
}

/// Resolve the stats panel's slot source. `switch_selected_wire` is the raw
/// `SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT` word, whose unset form is `usize::MAX`.
///
/// The second term is the window target, not a fresh precedence evaluation, so the panel and the
/// face never name two characters. `configured_autoload` applies only while the first two are
/// silent.
///
/// `None` means nothing named a slot, and the caller draws nothing (user directive 2026-09-04: "We
/// dont want any automatic fallbacks"). This used to end in `BestActiveFallback`, a scan returning
/// the highest-level slot with no relationship to the load. Run br-20260905-010646-bdbd measured it:
/// with `configured autoload slot=<unset> from nothing`, `selected_slot=usize::MAX`,
/// `expected_slot=-1` and `save_slot=-1`, the panel still rendered "Banon RL 150", a character no
/// channel had selected, under "PREPARING SAVE".
#[must_use]
pub fn loading_screen_stats_slot_source(
    switch_selected_wire: usize,
    window_target: Option<i32>,
    configured_autoload: Option<i32>,
    slot_count: i32,
) -> Option<StatsSlotSource> {
    let valid = |slot: i32| (0..slot_count).contains(&slot);
    if switch_selected_wire <= i32::MAX as usize {
        let selected = switch_selected_wire as i32;
        if valid(selected) {
            return Some(StatsSlotSource::SwitchSelection(selected));
        }
    }
    if let Some(slot) = window_target.filter(|&slot| valid(slot)) {
        return Some(StatsSlotSource::PortraitWindow(slot));
    }
    configured_autoload
        .filter(|&slot| valid(slot))
        .map(StatsSlotSource::ConfiguredAutoload)
}

/// Stability over freshness, for the duration of one loading-screen window.
///
/// [`portrait_target_slot_from_sources`] is re-evaluated on every kick, and its answer can change
/// mid-screen (the picker term expires on `IN_WORLD_REACHED` and precedence falls through to a
/// stale `save_slot`). Once a window commits to a target it keeps it; a resolved slot is adopted
/// only while the window has none.
///
/// `latched` is the window's committed target (`None` before the first resolution); callers reset
/// it on window close. Returns the slot to use and whether it is newly latching. Which slot is
/// correct is the load path's question, not this one's.
#[must_use]
pub fn portrait_window_target_slot(
    latched: Option<i32>,
    resolved: Option<i32>,
) -> (Option<i32>, bool) {
    portrait_window_target_slot_authoritative(latched, false, resolved, false).into_pair()
}

/// What one window's portrait target should be, and whether it is newly latching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortraitWindowTarget {
    /// The slot this window should use, or `None` while nothing has named one.
    pub slot: Option<i32>,
    /// True when this call is what commits the window to `slot`.
    pub latching: bool,
    /// True when the commit replaced a latch that had been adopted from a guess, because the user
    /// has now explicitly picked. Counted as `PORTRAIT_WINDOW_TARGET_PICK_PROMOTIONS`.
    pub promoted_by_pick: bool,
    /// The evidence the target now rests on. Store it every call, not only when `latching`: an
    /// agreeing resolution from a stronger source tightens the latch without changing the face.
    pub source: Option<PortraitSlotSource>,
}

impl PortraitWindowTarget {
    /// The legacy `(slot, latching)` pair, for callers that do not track latch authority.
    #[must_use]
    pub const fn into_pair(self) -> (Option<i32>, bool) {
        (self.slot, self.latching)
    }
}

/// [`portrait_window_target_slot`], except that a latch adopted from a guess yields once to the
/// user's own pick; a latch from the pick never yields.
///
/// Delegates to [`portrait_window_target_slot_by_evidence`], with "not pick" read as the weakest
/// source. Kept for the callers and repro tests written against the boolean form.
#[must_use]
pub fn portrait_window_target_slot_authoritative(
    latched: Option<i32>,
    latched_from_pick: bool,
    resolved: Option<i32>,
    resolved_from_pick: bool,
) -> PortraitWindowTarget {
    let as_source = |from_pick: bool| {
        if from_pick {
            PortraitSlotSource::UserPick
        } else {
            PortraitSlotSource::SaveSlot
        }
    };
    portrait_window_target_slot_by_evidence(
        latched,
        latched.map(|_| as_source(latched_from_pick)),
        resolved.map(|slot| (slot, as_source(resolved_from_pick))),
    )
}

/// Stability over freshness, except against strictly better evidence: a committed target yields
/// only to a [`PortraitSlotSource`] that outranks the one it was committed from, and only when the
/// slot differs. A pick is the top rank, so nothing moves it.
///
/// On a System->Quit->Load switch across save files the slot registers are briefly stale: the
/// window latches off `ac0`, and the load-request register names the real slot later. Since
/// `RequestSlot > SaveSlot`, the window follows it. Rank only rises within a window, so there are
/// at most two retargets.
///
/// `latched_source` is what the caller stored from the previous call; `None` beside `Some(slot)` is
/// read as the weakest rank.
#[must_use]
pub fn portrait_window_target_slot_by_evidence(
    latched: Option<i32>,
    latched_source: Option<PortraitSlotSource>,
    resolved: Option<(i32, PortraitSlotSource)>,
) -> PortraitWindowTarget {
    match (latched, resolved) {
        (Some(held), Some((fresh, fresh_source))) => {
            let held_source = latched_source.unwrap_or(PortraitSlotSource::SaveSlot);
            if held != fresh && fresh_source > held_source {
                PortraitWindowTarget {
                    slot: Some(fresh),
                    latching: true,
                    promoted_by_pick: fresh_source == PortraitSlotSource::UserPick,
                    source: Some(fresh_source),
                }
            } else {
                // Keep the target; the source still rises to the best that agreed with it.
                PortraitWindowTarget {
                    slot: Some(held),
                    latching: false,
                    promoted_by_pick: false,
                    source: Some(if held == fresh {
                        held_source.max(fresh_source)
                    } else {
                        held_source
                    }),
                }
            }
        }
        // A momentarily invalid register must not demote the latch.
        (Some(held), None) => PortraitWindowTarget {
            slot: Some(held),
            latching: false,
            promoted_by_pick: false,
            source: latched_source,
        },
        (None, Some((fresh, fresh_source))) => PortraitWindowTarget {
            slot: Some(fresh),
            latching: true,
            promoted_by_pick: false,
            source: Some(fresh_source),
        },
        (None, None) => PortraitWindowTarget {
            slot: None,
            latching: false,
            promoted_by_pick: false,
            source: None,
        },
    }
}

/// The same-identity bridge hold: may the head published for the previous loading window keep
/// displaying across a switch rearm, instead of being cleared as a possible wrong character?
///
/// Both hashes come from the same slot's ProfileSummary record (at rearm, and at the previous
/// window's build kick), so a match only says the record's name did not change, never that it
/// describes the character about to load: on run br-20260822-040913-f0f4 the record named the
/// wrong character and the hold matched anyway. A changed hash proves a different character; a
/// match is provisional, for [`bridge_hold_face_verdict`] to revoke.
///
/// `*_slot_tag` is the wire form used by `LS_PORTRAIT_PUBLISHED_SLOT`: **slot + 1**, so 0 means
/// "no slot". A 0 hash means "unknown name", which is never treated as agreement.
#[must_use]
pub const fn same_identity_bridge_hold(
    have_head: bool,
    incoming_slot_tag: usize,
    incoming_name_hash: usize,
    published_slot_tag: usize,
    published_name_hash: usize,
) -> bool {
    have_head
        && incoming_slot_tag != 0
        && incoming_slot_tag == published_slot_tag
        && incoming_name_hash != 0
        && incoming_name_hash == published_name_hash
}

/// What an independent identity signal says about an outstanding provisional bridge hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeHoldVerdict {
    /// No provisional hold is outstanding -- either none was taken, or this window already
    /// published its own head and superseded it. Nothing to say.
    NoHold,
    /// The signal is about a different slot than the held head. Not evidence either way.
    OtherSlot,
    /// No fingerprint exists for this slot. The hold stays up, unproven; absence of evidence is
    /// never reported as agreement.
    NoEvidence,
    /// The record agrees with its fingerprint: it was not rewritten under the slot. Not
    /// "confirmed"; only this window publishing its own frame proves the head.
    Unrefuted,
    /// The record the portrait is about to build from is a different character than the one whose
    /// fingerprint was taken for this slot. The held head cannot be right; drop it.
    Revoke,
}

/// Judge an outstanding provisional hold against the record-vs-preview face fingerprint taken at
/// the build kick.
///
/// The only identity signal that checks the record against a source outside it:
/// `preview_face_hash` is hashed from the picked save's bytes when the foreign-save preview writes
/// the slot, `record_face_hash` from the live record at the kick. Every other signal reads the
/// record on both sides. It arrives at the first build kick, ~1.4s after the rearm that takes the
/// hold, which is why the hold is provisional.
///
/// `held_slot_tag` is slot+1 of the outstanding hold (0 = none); `kick_slot` is the raw slot index
/// the kick is building. A 0 `preview_face_hash` means the slot has no fingerprint.
#[must_use]
pub const fn bridge_hold_face_verdict(
    held_slot_tag: usize,
    kick_slot: i32,
    record_face_hash: usize,
    preview_face_hash: usize,
) -> BridgeHoldVerdict {
    if held_slot_tag == 0 {
        return BridgeHoldVerdict::NoHold;
    }
    if kick_slot < 0 || held_slot_tag != (kick_slot as usize) + 1 {
        return BridgeHoldVerdict::OtherSlot;
    }
    if preview_face_hash == 0 {
        return BridgeHoldVerdict::NoEvidence;
    }
    if record_face_hash == preview_face_hash {
        BridgeHoldVerdict::Unrefuted
    } else {
        BridgeHoldVerdict::Revoke
    }
}

impl BridgeHoldVerdict {
    /// True only when the held head must be dropped, so a caller can act without matching on
    /// every arm.
    #[must_use]
    pub const fn revokes(self) -> bool {
        matches!(self, Self::Revoke)
    }
}

#[cfg(test)]
mod tests;
