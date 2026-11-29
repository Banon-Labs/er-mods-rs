//! The moveset layer: firing a possessed creature's attacks.
//!
//! # Firing is a field write
//!
//! `CS::CSChrEventModule::RequestAnimation` is a renderer-visibility call the `ChrIns` update
//! overwrites every frame plus one `int` store into `CSChrEventModule+0x18 requestAnimationId`.
//! `CSChrEventModule::Update` consumes it once per frame, formats
//! `DLString::FormatW(L"%s%04d", L"W_Event", animId)`, and resolves it against the behaviour world
//! `PlayAnimationByBehaviorName` uses, so the clip brings its TimeAct hitbox, VFX, sound and root
//! motion.
//!
//! Root motion: possession's co-location request is written only to the player's `ChrCtrl`
//! (`driver.rs`: `state.player.request_move(...)`), never the creature's, and attack root motion
//! rides the same mechanism as walking (`[vt+0x50]` -> `CSChrActionRequestModule` -> locomotion
//! clips). A lunge's `CSChrBehaviorModule+0x30` reading has not been captured.
//!
//! An id with no transition in the graph resolves cleanly and does nothing (the median creature
//! declares 1366 event names and can fire 580), so the fireability gate runs offline in
//! `scripts/er-moveset-table-gen.py` and ships as [`table`].
//!
//! # Grabs
//!
//! `CS::ChrDamageModule::ApplyDamage` reads the landed hit's `AtkParam.throwTypeId`; if non-zero it
//! calls `CSChrThrowModule::InitThrow(attackerThrowModule, victimChrIns, throwTypeId)` before any
//! damage and returns early when accepted. `CSThrowNode::ValidateAttemptAndReturnParamId` scans
//! `ThrowParam` for (attacker `ChrIns::npcId`, victim `ChrIns::npcId`, `throwTypeId`), and
//! `PlayThrowAnim` plays the bare names `W_ThrowAtk`/`W_ThrowDef`, so no 4000-band event name is
//! reachable. The initiators are 153 ordinary 3000-band attacks across 78 creatures, marked by a
//! param join in the generator; [`table::Throw`] carries the victim and range.
//!
//! # TimeAct ownership
//!
//! A creature's animations need not live under its own id: c4351 Godrick Knight's `.anibnd` holds
//! only `skeleton.hkx`, and the 435x family plays out of `c4350.anibnd.dcx`
//! (`INTERROOT_win64/chr/c4350/tae/c4350.tae`). `NpcParam.behaviorVariationId` is
//! `<family> * 100 + <variant>` (43500 ships under `c4350`), and the generator falls back to the
//! family base's TimeAct (`tae_paths_for_chr`), which took the table from 4,669 attacks to 7,174.
//! c3020, c4250, c5194, c5261 and c5560 have no `.tae` under either id in the current extraction.
//! Held by `scripts/er-moveset-coverage.py --check` and
//! `only_a_handful_of_creatures_in_the_shipped_table_have_no_attacks_at_all` in [`table`].
//!
//! # Parts
//!
//! * [`table`] -- what each creature can do, decided offline. Integers only.
//! * [`dispatch`] -- four buttons onto 8-60 attacks, by distance band, rank cycling and the
//!   per-hand attack-set page.
//! * [`chain`] -- cancel discipline: when a press may fire (`CSChrEventModule::Update` gates on
//!   nothing about the current animation). Never interrupt.
//! * [`watchdog`] -- forces idle when an animation strands the creature, and denies it afterwards.
//! * [`derived`] -- writes every decision and denial reason where the player can read it.
//!
//! # Open seams
//!
//! * The cancel window is read one frame late (see [`chain`]).
//! * Ids with no `W_Event` name (dodges, goal actions, ride sets) go through
//!   `PlayAnimationByBehaviorName`, the crate's one game function address; `W_Event` is preferred
//!   wherever it resolves.
//! * The dispatcher bands on the nearest hostile, not a lock-on target (`CSLockTgtMan` is not
//!   modelled or verified on 1.17).
//! * A move whose only damage row is a zero-damage marker has [`table::Reach::Unknown`]; root
//!   motion travel is not in the table.
//! * A player-victim grab is refused while possessing: both hit-resolution routines clear the
//!   victim through `IsImmuneToAttack`, which reads the neuter's `chrFlags1c5 & 0x10` (see
//!   [`crate::possess::layout::chr_ins::INVINCIBLE`]). `IsImmuneToThrow` (`+0x1E0`, against
//!   `+0x1D8`) does not read the bit but is never reached. 188 of the 206 rows with a non-zero
//!   `throwTypeId` leave the `AtkParam.isDisableNoDamage` escape at 0.
//! * Unproven: co-op, where `ThrowParam.DefChrId` 0 matches a second player's `ChrIns::npcId` 0
//!   too.

pub(crate) mod banner;
pub(crate) mod chain;
pub(crate) mod derived;
pub(crate) mod dispatch;
pub(crate) mod table;
pub(crate) mod watchdog;

#[cfg(test)]
mod tests {
    /// The generator and this crate agree on every table code, asserted against the generator's
    /// source text (no shared header).
    #[test]
    fn the_generator_and_the_parser_agree_on_every_code() {
        let generator = include_str!("../../../../scripts/er-moveset-table-gen.py");
        for expected in [
            "BUCKET_LIGHT, BUCKET_HEAVY, BUCKET_RANGED, BUCKET_MOVEMENT = 0, 1, 2, 3",
            "REACH_UNKNOWN, REACH_CLOSE, REACH_MID, REACH_FAR = 0, 1, 2, 3",
            "DENY_NOT_FIREABLE = 1",
            "DENY_NO_CLIP = 2",
            "DENY_NO_DAMAGE_WINDOW = 3",
            "DENY_MISSING_ATK_ROW = 4",
            "DENY_SPEFFECT_ONLY = 5",
            "DENY_UNRESOLVED_BEHAVIOR = 6",
            // The prefix table, indexed by both sides.
            "'W_Event',",
            "'W_Attack',",
            "'W_Step',",
            "'W_GuardAttack',",
            "'W_GoalAction',",
            "'W_Ride_Attack_',",
            "'W_RideStep',",
            "'W_Ridden_Enemy_Attack',",
            "'W_Ride_Enemy_Attack',",
            "'W_Ridden_Enemy_Step',",
            "'W_Ride_Enemy_Step',",
            "DENY_UNUSABLE_AT_RUNTIME = 9",
            // The grab join.
            "DENY_THROW_RESULT_CLIP = 10",
            "ATK_THROW_FIELD = 'throwTypeId'",
            "'AtkChrId', 'DefChrId', 'throwTypeId', 'Dist'",
            // The chain window: 86 is the creature cancel-into-attack flag, 4 the player one.
            "CANCEL_ATTACK_FLAG_TYPES = (86, 4)",
            "CHR_ACTION_FLAG_ARG = 0",
            "TABLE_VERSION = 4",
        ] {
            assert!(
                generator.contains(expected),
                "the generator no longer says `{expected}` -- the shipped table's codes and this \
                 crate's enums have drifted apart"
            );
        }
    }

    /// The generator's attack band is still the band the table is built from (an offline scan
    /// range; nothing at runtime compares an id against it).
    #[test]
    fn the_generator_still_builds_the_table_from_the_attack_band() {
        let generator = include_str!("../../../../scripts/er-moveset-table-gen.py");
        assert!(generator.contains("ATTACK_BAND = (3000, 3999)"));
    }
}
