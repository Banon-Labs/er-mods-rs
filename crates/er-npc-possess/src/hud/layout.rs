//! The two structs the HUD retarget touches, and the build gate in front of them. Separate from
//! `possess::layout` (separate evidence); the shared `CSChrDataModule.hp` is asserted equal by a
//! test below.
//!
//! # Where the offsets were read
//!
//! From `eldenring-deobf-1.17.2.bin` (2.7.2.0) inside `CSFeManImp::UpdatePlayerComponents`
//! (`0x140773db0`, `.pdata` length `0x16c2`); the span agreed instruction for instruction on
//! 1.16.2, 1.17.0 and 1.17.1:
//!
//! | field | 2.7.2.0 | instruction |
//! |---|---|---|
//! | `ChrIns+0x190`, `+0x00` | `0x140773eb3` | `mov rcx,[r12+0x190]` ; `mov rax,[rcx]` |
//! | `playerHp` <- `hp` | `0x140773ebe` | `mov ecx,[rax+0x138]` ; `mov [rsi+0x84],ecx` |
//! | `maxRecoverableHp` | `0x140773eda` | `mov [rsi+0x88],eax` after `call GetMaxRecoverableHp` |
//! | `hpMax` <- `hpMax` | `0x140773eeb` | `mov ebx,[rcx+0x13c]` ... `sub eax,ebx` ; `mov [rsi+0x8c],eax` |
//! | `hpMaxUncapped` | `0x140773f0e` | `mov [rsi+0x90],eax` after `call GethpMaxUncapped` |
//! | `fp` <- `fp` | `0x140773f26` | `mov eax,[rcx+0x148]` ; `mov [rsi+0x98],eax` |
//! | `fpMax` <- `fpMax` | `0x140773f3d` | `mov eax,[rcx+0x14c]` ; `mov [rsi+0xa4],eax` |
//! | `stamina` <- `stamina` | `0x140773f5b` | `mov eax,[rcx+0x154]` ; `mov [rsi+0xac],eax` |
//! | `staminaMax` <- `staminaMax` | `0x140773f72` | `mov eax,[rcx+0x158]` ; `mov [rsi+0xb8],eax` |
//!
//! `rsi` is the `CSFeManImp` (`mov rsi,rcx` at `0x140773df4`). The two callees are the leaves
//! [`crate::hud::vitals`] transcribes: `GetMaxRecoverableHp` at `0x140437870` is
//! `cvttss2si eax,[rcx+0x160]` ; `add eax,[rcx+0x138]` ; `ret`, which pins `recoverableHpLeft` at
//! `+0x160`, and `GethpMaxUncapped` at `0x1404378b0` is `mov eax,[rcx+0x140]` ; `ret`.
//!
//! The last-write-wins claim in `crate::hud::detour` was checked the same way: `CSFeManImp::Update`
//! (`0x140772f00`, length `0x195`) and all eighteen of its direct callees that have a `.pdata`
//! start agreed with 1.17.1 instruction for instruction once rip-relative displacements were
//! masked.
//!
//! Corroboration for 1.16.2 and 1.17 (not per-site proof): `scripts/re117_module_field_scan.py`
//! sweeps every `componentContainer+0x190` -> `module+0x00` -> `[module+disp]` chain in both flat
//! images and finds the same six data-module offsets with identical site counts -- `+0x138` 47/47,
//! `+0x13c` 15/15, `+0x148` 11/11, `+0x14c` 11/11, `+0x154` 11/11, `+0x158` 8/8. Per-site proof is
//! the vitals span above plus the `offset_of!` cross-check in `crate::hud::detour`.
//!
//! `ChrIns` grew eight bytes at `+0x3b8` on 1.17 with its size unchanged, so a stale offset reads
//! a neighbour without faulting; [`Layout::for_build`] answers `None` on an unmeasured build.
//!
//! # Names
//!
//! Taken by name from `getStructure` in the 1.16.2 named Ghidra dump:
//! `FrontEndViewValues` (`playerHp`, `maxRecoverableHp`, `hpMax`, `hpMaxUncapped`, `fp`, `fpMax`,
//! `stamina`, `staminaMax`) and `CSChrDataModule` (`hp`, `hpMax`, `hpMaxUncapped`, `fp`, `fpMax`,
//! `stamina`, `staminaMax`, `recoverableHpLeft`). `CSChrDataModule`'s names independently agree
//! with `fromsoftware-rs`'s model of the same struct, which is asserted in `hud::detour`.

// Pure constants, ungated so the tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use er_game_base::game_build::{FileVersion, SUPPORTED_FILE_VERSION};

/// `CSFeManImp+0x80`, where `FrontEndViewValues` begins. Test-only: [`ViewOffsets`] are quoted as
/// `[rsi+0xNN]` from the `CSFeManImp`, and the curated struct names the same fields at
/// `0xNN - 0x80`.
#[cfg(test)]
const FRONT_END_VIEW_VALUES: usize = 0x80;

/// What the HUD reads, as offsets from the `CSFeManImp`; only these eight are overwritten.
///
/// `hpMax` is not the maximum: the game computes `view.hpMax = data.hpMaxUncapped - data.hpMax`,
/// the lost max (the bar's darkened right-hand segment, zero with no reduction). The full width is
/// [`ViewOffsets::hp_max_uncapped`]. See [`crate::hud::vitals::Source::view`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ViewOffsets {
    /// `FrontEndViewValues.playerHp`, `int`. Current HP.
    pub(crate) player_hp: usize,
    /// `maxRecoverableHp`, `int`. The far end of the rally segment.
    pub(crate) max_recoverable_hp: usize,
    /// `hpMax`, `int` -- the lost max, not the max. See the struct docs.
    pub(crate) hp_max: usize,
    /// `hpMaxUncapped`, `int`. The bar's full width.
    pub(crate) hp_max_uncapped: usize,
    /// `fp`, `int`.
    pub(crate) fp: usize,
    /// `fpMax`, `int`.
    pub(crate) fp_max: usize,
    /// `stamina`, `int`.
    pub(crate) stamina: usize,
    /// `staminaMax`, `int`.
    pub(crate) stamina_max: usize,
}

/// Where the values come from, as offsets from the `CSChrDataModule`.
///
/// Reached as the game does (`ChrIns+0x190` `componentContainer`, slot `+0x00`): the generic data
/// module every `ChrIns` has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceOffsets {
    /// `CSChrDataModule.hp`.
    pub(crate) hp: usize,
    /// `hpMax`. The effective maximum, i.e. `GetHpRate`'s denominator.
    pub(crate) hp_max: usize,
    /// `hpMaxUncapped`. Populated for NPCs: 1.16.2 `FUN_140438a50` writes it from `NpcParam.hp`,
    /// the same value it gives `hpBase`.
    pub(crate) hp_max_uncapped: usize,
    /// `recoverableHpLeft`, a `f32`. The rally pool.
    pub(crate) recoverable_hp: usize,
    /// `fp`.
    pub(crate) fp: usize,
    /// `fpMax`. Zero on essentially every creature; see [`crate::hud::vitals`].
    pub(crate) fp_max: usize,
    /// `stamina`.
    pub(crate) stamina: usize,
    /// `staminaMax`.
    pub(crate) stamina_max: usize,
}

/// Both halves, for one build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) view: ViewOffsets,
    pub(crate) source: SourceOffsets,
}

/// The offsets as measured on 2.7.2.0 (the same values 1.16.2, 1.17.0 and 1.17.1 had).
pub(crate) const MEASURED: Layout = Layout {
    view: ViewOffsets {
        player_hp: 0x84,
        max_recoverable_hp: 0x88,
        hp_max: 0x8c,
        hp_max_uncapped: 0x90,
        fp: 0x98,
        fp_max: 0xa4,
        stamina: 0xac,
        stamina_max: 0xb8,
    },
    source: SourceOffsets {
        hp: 0x138,
        hp_max: 0x13c,
        hp_max_uncapped: 0x140,
        recoverable_hp: 0x160,
        fp: 0x148,
        fp_max: 0x14c,
        stamina: 0x154,
        stamina_max: 0x158,
    },
};

impl Layout {
    /// The layout for the running build, or `None` when nobody has measured it.
    ///
    /// `None` is what stops the detour being installed. It is the honest answer and the only safe
    /// one: on 1.17 a wrong `ChrIns`-relative offset lands on a live neighbouring field rather
    /// than on unmapped memory, so a guess here would not crash, it would quietly drive the
    /// player's HP bar from whatever happens to sit eight bytes along.
    #[must_use]
    pub(crate) fn for_build(version: Option<FileVersion>) -> Option<Self> {
        // Read out of the 2.7.2.0 image; see the module docs for the sites.
        (version? == SUPPORTED_FILE_VERSION).then_some(MEASURED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gate: the measured build, and `None` for everything else including the host.
    #[test]
    fn the_layout_is_known_for_the_measured_build_and_nothing_else() {
        assert_eq!(
            Layout::for_build(Some(SUPPORTED_FILE_VERSION)),
            Some(MEASURED)
        );
        assert_eq!(
            Layout::for_build(Some(FileVersion {
                major: 2,
                minor: 7,
                build: 1,
                revision: 0,
            })),
            None,
            "1.17.1 is no longer measured"
        );
        assert_eq!(
            Layout::for_build(Some(FileVersion {
                major: 2,
                minor: 8,
                build: 0,
                revision: 0,
            })),
            None,
            "an unmeasured build must refuse, not reuse"
        );
        assert_eq!(Layout::for_build(None), None, "the host has no game image");
    }

    /// `CSChrDataModule.hp` agrees with the possession engine's table.
    #[test]
    fn the_shared_data_module_offset_agrees_with_the_possession_table() {
        assert_eq!(
            MEASURED.source.hp,
            crate::possess::layout::chr_data_module::HP
        );
    }

    /// Every view field is a distinct 4-byte slot inside `FrontEndViewValues`.
    #[test]
    fn the_eight_view_offsets_are_distinct_and_do_not_overlap() {
        let all = [
            MEASURED.view.player_hp,
            MEASURED.view.max_recoverable_hp,
            MEASURED.view.hp_max,
            MEASURED.view.hp_max_uncapped,
            MEASURED.view.fp,
            MEASURED.view.fp_max,
            MEASURED.view.stamina,
            MEASURED.view.stamina_max,
        ];
        let mut sorted = all;
        sorted.sort_unstable();
        for pair in sorted.windows(2) {
            assert!(
                pair[1] - pair[0] >= 4,
                "{:#x} and {:#x} overlap as 4-byte ints",
                pair[0],
                pair[1]
            );
        }
        // Past the sub-object's 4-byte leading flag.
        for offset in all {
            assert!(
                offset > FRONT_END_VIEW_VALUES,
                "{offset:#x} is not inside FrontEndViewValues"
            );
        }
    }

    /// The source vitals form the dump's contiguous block.
    #[test]
    fn the_source_offsets_form_the_contiguous_vitals_block() {
        assert_eq!(MEASURED.source.hp_max - MEASURED.source.hp, 4);
        assert_eq!(MEASURED.source.hp_max_uncapped - MEASURED.source.hp_max, 4);
        assert_eq!(MEASURED.source.fp_max - MEASURED.source.fp, 4);
        assert_eq!(MEASURED.source.stamina_max - MEASURED.source.stamina, 4);
        // `hpBase` and `fpBase` sit in the 8-byte gaps.
        assert_eq!(MEASURED.source.fp - MEASURED.source.hp_max_uncapped, 8);
        assert_eq!(MEASURED.source.stamina - MEASURED.source.fp_max, 8);
    }

    /// The rally source, the only float, sits past the integer block.
    #[test]
    fn the_rally_source_sits_past_the_integer_block() {
        const {
            assert!(MEASURED.source.recoverable_hp > MEASURED.source.stamina_max);
            // `staminaBase` is the field between them.
            assert!(MEASURED.source.recoverable_hp - MEASURED.source.stamina_max == 8);
        }
    }
}
