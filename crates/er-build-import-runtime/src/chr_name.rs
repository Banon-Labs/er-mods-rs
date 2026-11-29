//! Adopting the imported build's name as the character's name.
//!
//! Elden Ring has no rename UI. The name lives in three places inside `PlayerGameData` and two on
//! disk (static RE of the 1.16.2 image, 2026-08-30; addresses are 2.7.2.0):
//!
//! | where | who reads it | how it is written |
//! |---|---|---|
//! | `PGD+0x9c`, `wchar_t[17]` | serialized into the save; this repo's own stats/portrait readers | `CopyChrName`'s copy loop |
//! | `PGD+0x8e8`, `CSWordCheckedStringInternal*` | `0x14025f8f0`, and through it `CS::ProfileSummary`'s slot update (2.7.2.0 `0x140262280`) and `CS::GetPlayerChrName` (the overhead nameplate) | refreshed by `CopyChrName` from `+0x9c` |
//! | `PGD+0x8f8`, a second such string | main-player variant, word-check flag set | refreshed by `CopyChrName` from `+0x9c` |
//! | `CS::ProfileSummary` record `+0x00`, `0x22` bytes | the save-slot list, the title Continue row, the loading-screen portrait | `wcsncpy`'d out of `0x14025f8f0` by the game, at every save |
//! | `.sl2` slot body `+0x94`, and `USER_DATA010` record `+0x02` | a container's slot list, including a foreign one | serialized by the game, at every save |
//!
//!
//! Only the first three are touched, through the one native below; the game writes the last two
//! from them at every save. Storing a name straight into a `ProfileSummary` record is a mistake
//! that can persist into a user's container.
//!
//! The on-disk copies agree at the next save, which under the product DLL is only the System>Quit
//! **Save Game** row (`er-save-suppress` swallows the rest).

use crate::read_character::{pgd, read_character_name};
use er_build_import_core::chr_name::{CHR_NAME_MAX_UNITS, clamp_to_field};
use er_game_base::rva::PLAYER_GAME_DATA_COPY_CHR_NAME_RVA;

/// `CS::PlayerGameData::CopyChrName(PlayerGameData*, const wchar_t*)`. RCX/RDX, no return.
type CopyChrNameFn = unsafe extern "system" fn(usize, *const u16);

// The core's clamp is pinned to the upstream name field, so a resized name window fails the build
// instead of writing a name the native refuses.
const _: () = assert!(CHR_NAME_MAX_UNITS == pgd::NAME_LEN_U16 - 1);

/// What the name pass did. Every variant is distinct: several leave the character untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameOutcome {
    /// The name changed, and the read-back confirms it.
    Applied {
        /// What the character was called before.
        before: String,
        /// What it is called now -- the clamped form, not the build's raw name.
        after: String,
        /// Whether the build's name did not fit and was cut to `CHR_NAME_MAX_UNITS`.
        truncated: bool,
    },
    /// The character already has this name; nothing was written.
    AlreadyNamed(String),
    /// The build carries no name that survives cleaning, so the character keeps its own.
    NothingToAdopt,
    /// `CopyChrName` is refused on the running build (only 2.7.2.0 is measured). The character
    /// keeps its name.
    Refused,
    /// The call was made and the field does not hold what was asked for.
    ReadBackDisagreed {
        /// What was asked for.
        wanted: String,
        /// What `PGD+0x9c` holds instead.
        got: String,
    },
}

impl NameOutcome {
    /// One log line's worth of what happened.
    pub fn label(&self) -> String {
        match self {
            NameOutcome::Applied {
                before,
                after,
                truncated,
            } => {
                let cut = if *truncated {
                    format!(
                        " (the build's name did not fit {CHR_NAME_MAX_UNITS} UTF-16 units and was cut)"
                    )
                } else {
                    String::new()
                };
                format!("{before:?} -> {after:?}{cut}")
            }
            NameOutcome::AlreadyNamed(name) => format!("already {name:?}, left alone"),
            NameOutcome::NothingToAdopt => {
                "the build names nothing usable, character keeps its name".to_owned()
            }
            NameOutcome::Refused => {
                "NOT APPLIED -- `CS::PlayerGameData::CopyChrName` is refused on the running build \
                 (only 2.7.2.0 is measured). The character keeps the name it had."
                    .to_owned()
            }
            NameOutcome::ReadBackDisagreed { wanted, got } => {
                format!("FAILED -- asked for {wanted:?}, PlayerGameData holds {got:?}")
            }
        }
    }

    /// The name the character ends up with, when this pass is what gave it one.
    pub fn adopted(&self) -> Option<&str> {
        match self {
            NameOutcome::Applied { after, .. } => Some(after.as_str()),
            _ => None,
        }
    }
}

/// Give the live character the build's name, as far as the game allows.
///
/// The native writer, not a store into `PGD+0x9c`: the array is one of three places (see the
/// module header), and the save-slot list and nameplate read the other two.
///
/// Reading back `PGD+0x9c` suffices: the copy loop is its only writer and the same function then
/// refreshes `+0x8e8` and `+0x8f8` from it unconditionally. The loop is inside `wcslen < 0x11`,
/// so a name refused for length leaves the old one there.
///
/// # Safety
///
/// Game thread, character loaded, `pgd` a live `PlayerGameData*`.
pub unsafe fn adopt_build_name(module_base: usize, pgd: usize, build_name: &str) -> NameOutcome {
    let Some(clamped) = clamp_to_field(build_name) else {
        return NameOutcome::NothingToAdopt;
    };
    // Safety: the caller's contract.
    let before = unsafe { read_character_name(pgd) };
    if before == clamped.text {
        return NameOutcome::AlreadyNamed(before);
    }
    let Some(address) = crate::native::resolve(
        module_base,
        PLAYER_GAME_DATA_COPY_CHR_NAME_RVA,
        "CS::PlayerGameData::CopyChrName",
    ) else {
        return NameOutcome::Refused;
    };
    // Safety: the address was resolved for the running build immediately above.
    let copy_chr_name: CopyChrNameFn = unsafe { core::mem::transmute(address) };
    // Safety: `pgd` is live per the caller's contract, and `buffer` is a NUL-terminated UTF-16
    // string of at most CHR_NAME_MAX_UNITS units, neither of which the native checks. Borrowed for
    // the call only.
    unsafe { copy_chr_name(pgd, clamped.buffer.as_ptr()) };

    // Safety: as above.
    let after = unsafe { read_character_name(pgd) };
    if after == clamped.text {
        NameOutcome::Applied {
            before,
            after,
            truncated: clamped.truncated,
        }
    } else {
        NameOutcome::ReadBackDisagreed {
            wanted: clamped.text,
            got: after,
        }
    }
}
