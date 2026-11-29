//! Giving the live character the build's appearance.
//!
//! The write goes through `CS::PlayerGameData::CopyFaceDataFromBuffer(PlayerGameData*,
//! FaceDataBuffer*)`: storing 288 bytes into `PGD+0x760+0x08` would skip a version gate, leave a
//! derived block stale and bump no generation stamp
//! ([`er_game_base::rva::PLAYER_GAME_DATA_COPY_FACE_DATA_FROM_BUFFER_RVA`] documents each).
//!
//! # A character in the world re-renders by itself
//!
//! Read out of the 1.16.2 dump (`FUN_` names are 1.16.2) and found again on 2.7.2.0:
//!
//! 1. `PlayerIns::InitializeCharacterRendering` (2.7.2.0 `0x140651ef0`) runs
//!    `CSChrAsmModelIns::SetFaceData(playerIns->chrAsmModelIns,
//!    &GetPlayerGameData(chrIns)->faceData)`; the model instance holds a pointer to
//!    `PlayerGameData::faceData`, not a copy.
//! 2. `SetFaceData` caches the `FaceData+0x14c` generation stamp at `modelIns+0x308`.
//! 3. `CS::PlayerIns::PrePhysicsSafe1` calls `FUN_1409ec160` (2.7.2.0 `0x1409ed900`) every frame
//!    `chrAsmModelIns` is non-null, ending in `FUN_1409e9b20` (2.7.2.0 `0x1409eb2c0`): on a stamp
//!    difference it re-applies the face across the instance's 27 model slots and re-caches.
//!
//! `CopyFaceDataFromBuffer` bumps the stamp, so the next frame picks it up. The game uses the same
//! path for peers: `CS::PlayerIns::PopulateFromPcInfo` writes a face into a live `PlayerGameData`.
//!
//! The eight leading `i32`s are model ids (face mesh, hair, eyes, eyebrows, beard, accessories,
//! decal, eyelashes), consumed by 1.16.2 `FUN_1409e6fb0` (2.7.2.0 `0x1409e86f0`), which a live
//! `PlayerIns` reaches only through vtable slot `0x500`, dispatched once inside the `ChrSet`
//! load-state machine. So a hair change is expected to wait for the next load while sliders,
//! proportions and colour move immediately. `INFERRED` from a single-dispatch-site search;
//! check it on a live run.
//!
//! # The character's own buffer is edited
//!
//! The planner's format covers `buffer[0..264]`, neither the whole payload nor the header, so the
//! character's buffer is read and only that range overwritten: the header is one the game wrote and
//! the version gate cannot fail on an invented one.

use er_build_import_core::sliders::{self, SliderMap, SlidersRejection};
use er_game_base::rva::PLAYER_GAME_DATA_COPY_FACE_DATA_FROM_BUFFER_RVA;

use crate::read_character::pgd;

/// `CS::PlayerGameData::CopyFaceDataFromBuffer(PlayerGameData*, FaceDataBuffer*)`. RCX/RDX, no
/// return.
type CopyFaceDataFromBufferFn = unsafe extern "system" fn(usize, *const u8);

// Pinned to the upstream `FaceDataBuffer`: the callee copies a fixed `0x120` bytes without
// consulting the declared size, so a short source would be an out-of-bounds read.
const _: () = assert!(sliders::FACE_BUFFER_LEN == pgd::FACE_DATA_BUFFER_LEN);

/// What the appearance pass did.
///
///
/// Every outcome is distinct (as in [`crate::chr_name`]): several leave the character looking
/// untouched and only one is a defect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FaceOutcome {
    /// The appearance changed, and the read-back confirms the bytes landed.
    Applied {
        /// How many of the planner's 264 bytes differ from what the character had.
        changed_bytes: usize,
    },
    /// The character already looks like this; nothing was written.
    AlreadyWearing,
    /// The build names no appearance, or one this character's buffer cannot carry.
    NothingToAdopt(SlidersRejection),
    /// The character's own appearance could not be read, so there was nothing to write over.
    Unreadable,
    /// `CopyFaceDataFromBuffer` is refused on the running build (only 2.7.2.0 is measured).
    Refused,
    /// The call was made and the buffer does not hold what was asked for: the callee's version
    /// gate is a silent no-op when it refuses.
    ReadBackDisagreed {
        /// How many of the 264 bytes still disagree.
        differing_bytes: usize,
    },
}

impl FaceOutcome {
    /// One log line's worth of what happened.
    pub fn label(&self) -> String {
        match self {
            FaceOutcome::Applied { changed_bytes } => format!(
                "applied -- {changed_bytes} of {} slider byte(s) changed. Sliders, proportions \
                 and colours re-render on the next frame; hair and face-mesh ids are expected to \
                 wait for the next load",
                sliders::SLIDER_BYTES
            ),
            FaceOutcome::AlreadyWearing => {
                "the character already has this appearance, left alone".to_owned()
            }
            FaceOutcome::NothingToAdopt(why) => {
                format!("not applied -- {}", why.indicator())
            }
            FaceOutcome::Unreadable => "NOT APPLIED -- this character's own appearance could not \
                                        be read, so there was nothing to write over"
                .to_owned(),
            FaceOutcome::Refused => {
                "NOT APPLIED -- `CS::PlayerGameData::CopyFaceDataFromBuffer` has no verified \
                 mapping for the running build. The character keeps its appearance."
                    .to_owned()
            }
            FaceOutcome::ReadBackDisagreed { differing_bytes } => format!(
                "FAILED -- the call returned and {differing_bytes} slider byte(s) still disagree. \
                 The callee ignores a buffer whose version is not 4 without reporting it."
            ),
        }
    }

    /// Whether the character's appearance is now the build's.
    pub fn adopted(&self) -> bool {
        matches!(
            self,
            FaceOutcome::Applied { .. } | FaceOutcome::AlreadyWearing
        )
    }
}

/// Give the live character the build's appearance.
///
/// # Safety
///
/// Game thread, character loaded, `pgd_address` a live `PlayerGameData*`.
pub unsafe fn adopt_build_face(
    module_base: usize,
    pgd_address: usize,
    wanted: Option<&SliderMap>,
) -> FaceOutcome {
    let Some(wanted) = wanted.filter(|set| !set.is_empty()) else {
        return FaceOutcome::NothingToAdopt(SlidersRejection::Absent);
    };

    // The character's own buffer: the thing being edited and the only source of a valid header.
    // Safety: the caller's contract; the read is fault-checked.
    let Some(current) = (unsafe { crate::read_character::read_face_data(pgd_address) }) else {
        return FaceOutcome::Unreadable;
    };

    let mut next = current.clone();
    if let Err(why) = sliders::encode_into(wanted, &mut next) {
        return FaceOutcome::NothingToAdopt(why);
    }
    let changed_bytes = differing(&current, &next);
    if changed_bytes == 0 {
        return FaceOutcome::AlreadyWearing;
    }

    let Some(address) = crate::native::resolve(
        module_base,
        PLAYER_GAME_DATA_COPY_FACE_DATA_FROM_BUFFER_RVA,
        "CS::PlayerGameData::CopyFaceDataFromBuffer",
    ) else {
        return FaceOutcome::Refused;
    };
    // Safety: the address was resolved for the running build immediately above.
    let copy_face_data: CopyFaceDataFromBufferFn = unsafe { core::mem::transmute(address) };
    // Safety: `pgd_address` is live per the caller's contract, and `next` is exactly
    // `FACE_BUFFER_LEN` bytes, the fixed length the callee copies. Borrowed for the call only.
    unsafe { copy_face_data(pgd_address, next.as_ptr()) };

    // Safety: as above. Read back: the callee's only validation is `version == 4`, and failing it
    // returns normally having written nothing.
    let Some(after) = (unsafe { crate::read_character::read_face_data(pgd_address) }) else {
        return FaceOutcome::Unreadable;
    };
    let differing_bytes = differing(&after, &next);
    if differing_bytes == 0 {
        FaceOutcome::Applied { changed_bytes }
    } else {
        FaceOutcome::ReadBackDisagreed { differing_bytes }
    }
}

/// How many of the planner's [`sliders::SLIDER_BYTES`] differ between two whole buffers.
///
///
/// The only range either side writes; the header and the twelve-byte tail are excluded.
fn differing(left: &[u8], right: &[u8]) -> usize {
    let payload = sliders::FACE_BUFFER_PAYLOAD_OFFSET;
    let end = payload + sliders::SLIDER_BYTES;
    let (Some(left), Some(right)) = (left.get(payload..end), right.get(payload..end)) else {
        return sliders::SLIDER_BYTES;
    };
    left.iter().zip(right).filter(|(a, b)| a != b).count()
}
