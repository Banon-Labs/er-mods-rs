//! The spawn layer: create the creature, wait for it to become drivable, remove it afterwards.
//!
//! No residency check: nothing on the spawn path validates the chr id or consults a map asset
//! list. The UTF-16 name rides in `ChrSpawnRequest.model` into `ChrInitData.chrNameChrRes`, and the
//! `ChrIns` constructor's `CS::ChrRes` step machine at `ChrIns+0x28` acquires the chrbnd, anibnd,
//! behbnd and texbnd itself (`CSTalkDynamicChrCtrl` never touches `EneDatMan` either).
//!
//! The eight `ChrRes` states and eleven `EneDat` ones have no error edge or timeout: a chr id with
//! no chrbnd waits forever with a registered `ChrIns`. [`readiness`] owns the deadline and reports
//! the gate a bad pick died on. The only format check is [`request::MAX_CHR_ID`] (`c%04d`).
//!
//! `[spawn].distance_m` is a floor raised until the creature's capsule clears the player's
//! ([`placement`]).
//!
//! Two game function addresses, byte-verified and resolved through `game_rva_named`: see
//! [`game::SPAWN_DYNAMIC_CHR_RVA`] and [`game::REMOVE_CHR_INS_RVA`] (and why not
//! `SpawnSummonBuddy`). The readiness gates are field reads, one version-gated because its
//! `EneDat` offsets moved by `0x10` on 1.17.
//!
//! `RemoveChrIns` hands the character to `CSDelayDeleteMan` for destruction, so despawn comes
//! after the manipulator vptr is restored: `crate::possess::teardown::Step::DespawnCreature` sits
//! after `RestoreManipulatorVtable`, and a test pins the order.

pub(crate) mod placement;
pub(crate) mod readiness;
pub(crate) mod request;

#[cfg(windows)]
pub(crate) mod game;
