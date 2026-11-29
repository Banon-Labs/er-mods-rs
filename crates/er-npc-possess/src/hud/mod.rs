//! The HUD bars read the possessed creature.
//!
//! `CSFeManImp::UpdatePlayerComponents` fills the HUD from the raw `WorldChrManImp+0x1e508` main
//! player once a frame. [`detour`] lets the original run unchanged, then overwrites eight ints in
//! `CSFeManImp+0x80 FrontEndViewValues` from the creature's `CSChrDataModule`.
//!
//! * [`layout`]: the offsets and the build gate (`None` means no detour).
//! * [`vitals`]: the arithmetic, as a pure function.
//! * [`derived`]: the `[hud]` block of `er-npc-possess.derived.toml`.
//! * `detour` (windows only): the hook, its refusal path and teardown.
//!
//! Runes, armaments, the great rune and spell slots are left as written: they come from
//! `PlayerGameData` (`ChrIns` vtable `+0x168`) and `GetWeaponGaitemHandleBySlot` (`+0x230`), which
//! an `EnemyIns` answers with 0, so retargeting them would show an empty equipment HUD.

// The offsets, the arithmetic and the report are pure and stay ungated, so `cargo test` proves
// them on the host where the windows-only game bindings do not exist.
pub(crate) mod derived;
pub(crate) mod layout;
pub(crate) mod vitals;

#[cfg(windows)]
mod detour;

#[cfg(windows)]
pub(crate) use derived::{Decision, Off, render as render_derived};
#[cfg(windows)]
pub(crate) use detour::{follow, install, outcome, read_source, shutdown, stop};
