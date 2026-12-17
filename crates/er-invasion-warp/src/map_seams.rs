//! The world-map seams this DLL detours, and the guard that refuses to hook a wrong build.
//!
//! Every rva here is a 2.7.2.0 rva, byte-checked offline against `eldenring-deobf-1.17.2.bin` (and
//! at its 1.16.2 counterpart in `eldenring-deobf.bin`, where the seams were first reversed);
//! [`verify_seam`] re-reads each prologue from live memory before anything is patched. `FUN_` names
//! are 1.16.2 dump names; other addresses are 2.7.2.0 unless labelled.
//!
//! A prologue signature catches drift, not identity: the three `BonfireWarp*` param lookups share
//! the 12-byte prologue `40 57 48 83 ec 40 48 c7 44 24 20 fe`. Never relax a signature to fix a
//! mismatch.
//!
//! `er_hook`'s union dispatcher forwards four arguments; a seam with more needs its own typed
//! `MhHook` (`arg_count` records it).

/// One detour target: where it is, what it looks like, and how many arguments it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapSeam {
    /// Human name, used in the refusal log line.
    pub name: &'static str,
    /// `VA - 0x140000000`.
    pub rva: usize,
    /// First bytes of the function's prologue in the image the addresses were verified against.
    pub prologue: &'static [u8],
    /// Register/stack argument count.
    pub arg_count: usize,
}

impl MapSeam {
    /// Whether this seam can ride `er_hook`'s four-argument union dispatcher.
    #[must_use]
    pub const fn fits_union_dispatcher(&self) -> bool {
        self.arg_count <= UNION_DISPATCHER_ARG_COUNT
    }

    /// The absolute VA this seam was verified at in the RE notes. Test-only: shipped code names a
    /// seam by its rva, because the running game is not always mapped at the notes' base
    /// (`scripts/check-no-fixed-base-va.py`).
    #[cfg(test)]
    #[must_use]
    pub const fn verified_va(&self) -> usize {
        RE_IMAGE_BASE + self.rva
    }
}

/// Image base every VA in the RE notes is expressed against (`RVA = VA - this`). Test-only, for
/// the same reason as [`MapSeam::verified_va`].
#[cfg(test)]
pub const RE_IMAGE_BASE: usize = 0x1_4000_0000;

/// Arguments `er_hook`'s union dispatcher forwards. Exceeding this silently truncates.
pub const UNION_DISPATCHER_ARG_COUNT: usize = 4;

/// `CS::WorldMapViewModel::WorldMapViewModel` -- `0x140886a50` (1.16.2 `0x1408855b0`). The row
/// list at `+0x2d8` is populated here and nowhere else, so an epilogue hook here is the injection
/// seam for synthetic rows.
///
/// Built once per world entry: its lifetime is `MoveMapStep`'s. On 1.16.2 its only xref is
/// `FUN_1407ed840 @0x1407ed8d3` (`if (popupMenu->worldMapViewModel == NULL) { alloc(0x450,
/// MenuHeap); ctor(...) }`), called only from `FUN_140766010 @0x14076607b`, called only from
/// `MoveMapStep`'s constructor `@0x140af2e47` (`STEP_MoveMap_Init`). Teardown: `~MoveMapStep ->
/// FUN_140765fa0 @0x140af3eb5 -> FUN_1407ed790` runs the dtor, frees the block and nulls the slot.
///
/// - A map-layer switch (`FUN_1409c1fc0`) only mutates `dialog+0xa88` and re-sizes the clip pool,
///   so `VIEWMODEL_CTOR_HITS > 1` means the player moved maps.
/// - Nothing rebuilds the list: the grow helper, row ctor and row copy-ctor each have exactly one
///   caller, this one.
/// - The block is freed to the same heap size class, so keying on `this` is unsound.
pub const WORLDMAP_VIEWMODEL_CTOR: MapSeam = MapSeam {
    name: "CS::WorldMapViewModel::WorldMapViewModel",
    rva: 0x088_6a50,
    prologue: &[
        0x48, 0x8b, 0xc4, 0x55, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57,
    ],
    arg_count: 1,
};

/// `CS::SosSignMan::SetMultiplayJoinData` -- `0x1406fc820` (1.16.2 `0x1406fb520`). The single
/// function that writes every
/// CSGameMan field the invasion destination lives in, from a 128-byte server-pushed struct in RDX:
/// `SetTargetMapId` -> `GameMan+0xAC8`, `SetMultiplayJoinTargetBlockPos` -> `+0xAA0`,
/// `SetNPCInvadeTargetEntryPoint(0)` -> `+0xAF0` (hard zero, which is why that field always read
/// 0 in the RAM sampling).
///
/// The location filter judges here: the destination is decided and the player has not moved.
/// Measured live 2026-08-05: `ServerPushJoinData+0x00` was the only u32 of the 128 bytes equal to
/// the destination in `GameMan+0xAC8` (its reversed name `matchPlayerCount` is wrong).
pub const SET_MULTIPLAY_JOIN_DATA: MapSeam = MapSeam {
    name: "CS::SosSignMan::SetMultiplayJoinData",
    rva: 0x06f_c820,
    prologue: &[0x40, 0x53, 0x48, 0x81, 0xec, 0x80, 0x00, 0x00, 0x00],
    arg_count: 2,
};

/// `CS::CSSessionManager::JoinSession` -- `0x140cb1470` (1.16.2 `0x140cae640`). The call that
/// issues the Steam join RPC, and the last instant at which a rejected match is still free.
///
/// `SosSignMan::JoinSession` calls `SetMultiplayJoinData` and then this, 87 bytes later.
///
/// A rejection must be refused here: once this runs, `lobbyState` is `Joining`, and
/// `CSSessionManager::LeaveSession` (1.16.2 `0x140cae730`) only sets `disconnectRequested`, which
/// `CSSessionManagerImp::Update` (1.16.2 `0x140cafd10`) ignores while `Creating` or `Joining`. Run
/// `br-20260910-012622-fd23`: two rejections reached `Closing` in ~1.6s, two sat at `Joining` for
/// 30.2s and 30.3s. Returning `false` without the original leaves nothing to unwind: the caller's
/// `(0x25 >> lobbyState) & 1` guard admits only `None`, `CreateFailed` or `JoinFailed`.
pub const CS_SESSION_MANAGER_JOIN_SESSION: MapSeam = MapSeam {
    name: "CS::CSSessionManager::JoinSession",
    rva: 0x0cb_1470,
    prologue: &[0x88, 0x54, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x40],
    arg_count: 4,
};

/// Offset of the destination block id within `ServerPushJoinData`.
pub const JOIN_DATA_DESTINATION_BLOCK_OFFSET: usize = 0x00;

/// `FUN_1407a04f0` (2.7.2.0 `0x1407a1820`) -- the warp-job assembler. All five confirm routes
/// funnel through it, which makes it the single chokepoint before a MenuJob exists.
pub const WARP_JOB_ASSEMBLER: MapSeam = MapSeam {
    name: "warp job assembler (1.16.2 FUN_1407a04f0)",
    rva: 0x07a_1820,
    prologue: &[
        0x40, 0x55, 0x53, 0x56, 0x57, 0x41, 0x54, 0x41, 0x56, 0x41, 0x57, 0x48,
    ],
    arg_count: 4,
};

/// `FUN_140d26390` (2.7.2.0 `0x140d29200`) -- `BonfireWarpTabParam` row lookup (param table index
/// `0x2C`).
pub const BONFIRE_WARP_TAB_LOOKUP: MapSeam = MapSeam {
    name: "BonfireWarpTabParam lookup (1.16.2 FUN_140d26390)",
    rva: 0x0d2_9200,
    prologue: &[
        0x40, 0x57, 0x48, 0x83, 0xec, 0x40, 0x48, 0xc7, 0x44, 0x24, 0x20, 0xfe,
    ],
    arg_count: 2,
};

/// `FUN_140d26220` (2.7.2.0 `0x140d29090`) -- `BonfireWarpSubCategoryParam` row lookup (param
/// table index `0x2D`).
pub const BONFIRE_WARP_SUBCATEGORY_LOOKUP: MapSeam = MapSeam {
    name: "BonfireWarpSubCategoryParam lookup (1.16.2 FUN_140d26220)",
    rva: 0x0d2_9090,
    prologue: &[
        0x40, 0x57, 0x48, 0x83, 0xec, 0x40, 0x48, 0xc7, 0x44, 0x24, 0x20, 0xfe,
    ],
    arg_count: 2,
};

/// `BonfireWarpParamLookup` -- `0x140d28aa0` (1.16.2 `0x140d25c30`) (param table index `0x2B`).
pub const BONFIRE_WARP_PARAM_LOOKUP: MapSeam = MapSeam {
    name: "BonfireWarpParamLookup",
    rva: 0x0d2_8aa0,
    prologue: &[
        0x40, 0x57, 0x48, 0x83, 0xec, 0x40, 0x48, 0xc7, 0x44, 0x24, 0x20, 0xfe,
    ],
    arg_count: 2,
};

/// `CS::BonfireWarpParamLookupResult::GetBonfireEntityId` -- `0x140d284c0` (1.16.2
/// `0x140d25650`). Reads `param_row+0x08` and answers `-1` as `0`.
pub const GET_BONFIRE_ENTITY_ID: MapSeam = MapSeam {
    name: "BonfireWarpParamLookupResult::GetBonfireEntityId",
    rva: 0x0d2_84c0,
    prologue: &[
        0x48, 0x8b, 0x41, 0x08, 0x33, 0xc9, 0x48, 0x85, 0xc0, 0x74, 0x0f, 0x8b,
    ],
    arg_count: 2,
};

/// `FUN_140885ed0` (2.7.2.0 `0x140887370`) -- the `CS::WorldMapWarpPinData` copy-constructor. The
/// row owns two heap regions, so a `memcpy` double-frees at teardown. No symbol in the 1.16.2 dump.
pub const WORLDMAP_PIN_ROW_COPY_CTOR: MapSeam = MapSeam {
    name: "WorldMapWarpPinData copy-ctor (1.16.2 FUN_140885ed0)",
    rva: 0x088_7370,
    prologue: &[
        0x48, 0x89, 0x4c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x30, 0x48, 0xc7,
    ],
    arg_count: 2,
};

/// `FUN_14088b7b0` (2.7.2.0 `0x14088cc50`) -- the `CS::WorldMapWarpPinData` constructor, called
/// by the ViewModel ctor as `(dst, &mapCoords, &bonfireLookupResult)`.
pub const WORLDMAP_PIN_ROW_CTOR: MapSeam = MapSeam {
    name: "WorldMapWarpPinData ctor (1.16.2 FUN_14088b7b0)",
    rva: 0x088_cc50,
    prologue: &[
        0x40, 0x55, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57,
    ],
    arg_count: 3,
};

/// `FUN_14088bac0` (2.7.2.0 `0x14088cf60`) -- the `CS::WorldMapWarpPinData` non-deleting
/// destructor. Destroys
/// `label[0..*(u64*)(row+0x230))` then the `+0x18` MenuString. Does not free the row storage.
/// The temp row used to build a pin must be destroyed with this; `free`/`operator delete`
/// instead corrupts the game heap.
pub const WORLDMAP_PIN_ROW_DTOR: MapSeam = MapSeam {
    name: "WorldMapWarpPinData dtor (1.16.2 FUN_14088bac0)",
    rva: 0x088_cf60,
    prologue: &[
        0x48, 0x89, 0x4c, 0x24, 0x08, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48, 0xc7,
    ],
    arg_count: 1,
};

/// `FUN_140888aa0` (2.7.2.0 `0x140889f40`) -- the row list's reserve/grow helper.
pub const WORLDMAP_PIN_LIST_GROW: MapSeam = MapSeam {
    name: "WorldMapPinDataList grow (1.16.2 FUN_140888aa0)",
    rva: 0x088_9f40,
    prologue: &[
        0x40, 0x57, 0x48, 0x83, 0xec, 0x20, 0x4c, 0x8b, 0xda, 0x4c, 0x8b, 0xd1,
    ],
    arg_count: 2,
};

/// `FUN_14088be50` (2.7.2.0 `0x14088d2f0`) -- the fast-travel list filter.
/// `(row /*RCX*/, categoryMask /*EDX*/, allowUnvisited /*R8B*/)` returns non-zero when the row
/// should be listed.
///
/// Not the map-marker visibility gate: all four callers (1.16.2 `0x1409cef10`, `0x1408803b0`,
/// `0x14088a6c0`, `0x14088aba0`) build the fast-travel list or the bookmark dialog, so pins drawn
/// while this reports `ours 0/0` is correct. The marker gate is `WorldMapPinData::UpdateVisible` (2.7.2.0 `0x14087c440`, 1.16.2
/// `0x14087afa0`, pin vtable slot 3),
/// which writes the per-row draw flag `row+0xc` from four tests: `IsOpen`, the map-layer bit
/// (`(row+0x60 >> FUN_140887e90(mapId)) & 1`), an any-label-enabled test, and a zoom threshold.
pub const WORLDMAP_ROW_FILTER: MapSeam = MapSeam {
    name: "WorldMapWarpPinData row filter (1.16.2 FUN_14088be50)",
    rva: 0x088_d2f0,
    prologue: &[
        0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x6c, 0x24, 0x10, 0x48, 0x89,
    ],
    arg_count: 3,
};

/// `CS::WorldMapAreaConverter::ConvertMsbCoordsToMapCoords` -- `0x1408775e0` (1.16.2
/// `0x140876140`). Produces the `WorldMapCoordinates{x, z}` a pin renders at.
///
/// The signature stops at 10 bytes, before the `disp32` of `mov rax,[rip+disp32]`, which
/// re-encodes every patch (1.16.2 `62 4c 3e 03`, 1.17 `d2 7c 3e 03`, 2.7.2.0 `32 a8 3e 03`) while
/// the body is otherwise byte-identical; `verify_seam` has no mask. The 10-byte prefix is unique in
/// each image (1.16.2, 1.17 and 2.7.2.0 all n=1).
pub const CONVERT_MSB_COORDS_TO_MAP_COORDS: MapSeam = MapSeam {
    name: "WorldMapAreaConverter::ConvertMsbCoordsToMapCoords",
    rva: 0x087_75e0,
    prologue: &[0x40, 0x53, 0x57, 0x48, 0x83, 0xec, 0x68, 0x48, 0x8b, 0x05],
    arg_count: 3,
};

/// `FUN_1409c6730` (2.7.2.0 `0x1409c7e30`) -- the builder for the native map markers our invasion
/// pins replace.
///
/// It reads `CSServerInterface->netPlayerWatcher->playRegionActivityList` and appends one
/// `CS::WorldMapPlayRegionData` row per entry into the map menu's `0x30`-stride list, then sizes
/// its sprite pool. Those rows are all the Map Functions row [`crate::map_pin_toggle`] rides ever
/// drew. The detour suppresses them by never entering the trampoline (so the `mov rax, rsp`
/// prologue's JMP-entry hazard does not apply): the list stays empty and nothing is written.
///
/// Prologue read from the running 1.17.1 process at `0x1409c7980` through Frida in run
/// `br-20260919-063332-c93b`; the same bytes open the 2.7.2.0 function in
/// `eldenring-deobf-1.17.2.bin`.
pub const WORLDMAP_NATIVE_MARKER_BUILD: MapSeam = MapSeam {
    name: "native map-marker builder (1.16.2 FUN_1409c6730)",
    rva: 0x09c_7e30,
    prologue: &[
        0x48, 0x8b, 0xc4, 0x55, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57,
    ],
    arg_count: 1,
};

/// `FUN_140887580` (2.7.2.0 `0x140888a20`) -- the writer behind the Map Functions row that now
/// toggles our pins. Two stores, byte-proven in `eldenring-deobf-1.17.1.bin` at `0x140888570`
/// (read back live too) and unchanged in 2.7.2.0 at `+0x9` and `+0x14`: `88 91 c5 03 00 00` is
/// `mov [rcx+0x3c5], dl`, the live flag [`crate::map_pin_toggle`] reads, and `88 98 f1 0f 00 00`
/// is `mov [rax+0xff1], bl`, the persisted copy in `CSMenuProfileSaveLoad` (`0xfc8 + 0x29`).
/// Not detoured; listed so the startup banner checks the flag owner's address.
pub const WORLDMAP_PIN_TOGGLE_SETTER: MapSeam = MapSeam {
    name: "map pin-toggle setter (1.16.2 FUN_140887580)",
    rva: 0x088_8a20,
    prologue: &[
        0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x0f, 0xb6, 0xda, 0x88, 0x91, 0xc5,
    ],
    arg_count: 2,
};

/// Every seam, for the startup self-check and the log banner.
pub const ALL_SEAMS: &[MapSeam] = &[
    WORLDMAP_VIEWMODEL_CTOR,
    WARP_JOB_ASSEMBLER,
    BONFIRE_WARP_TAB_LOOKUP,
    BONFIRE_WARP_SUBCATEGORY_LOOKUP,
    BONFIRE_WARP_PARAM_LOOKUP,
    GET_BONFIRE_ENTITY_ID,
    WORLDMAP_PIN_ROW_COPY_CTOR,
    WORLDMAP_PIN_ROW_CTOR,
    WORLDMAP_PIN_ROW_DTOR,
    WORLDMAP_PIN_LIST_GROW,
    WORLDMAP_ROW_FILTER,
    CONVERT_MSB_COORDS_TO_MAP_COORDS,
    WORLDMAP_NATIVE_MARKER_BUILD,
    WORLDMAP_PIN_TOGGLE_SETTER,
];

/// Why a seam could not be used. Every variant means "nothing was patched".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeamError {
    /// `GetModuleHandleA(NULL)` failed.
    ModuleBase(String),
    /// The prologue could not be read -- unmapped or protected.
    Unreadable { name: &'static str, address: usize },
    /// The detour gate refused the address: the running build is not 2.7.2.0, or the rva is not
    /// on the 2.7.2.0 detour allowlist. Distinct from [`Self::PrologueMismatch`]: here the address
    /// moved, and the fix is to re-measure the function, not the signature.
    RefusedForBuild {
        name: &'static str,
        /// The 2.7.2.0 address that was asked for.
        address: usize,
        /// `er_game_base::game_build::describe_build()` at the moment of the refusal.
        build: String,
    },
    /// The live bytes differ from the image these addresses were verified against.
    PrologueMismatch {
        name: &'static str,
        address: usize,
        expected: Vec<u8>,
        actual: Vec<u8>,
    },
}

impl core::fmt::Display for SeamError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::ModuleBase(detail) => write!(f, "game module base unavailable: {detail}"),
            Self::Unreadable { name, address } => {
                write!(f, "{name} @0x{address:x}: prologue unreadable")
            }
            Self::RefusedForBuild {
                name,
                address,
                build,
            } => write!(
                f,
                "{name}: the 2.7.2.0 address 0x{address:x} is refused as a detour target on the \
                 running build ({build}) -- refusing to hook. THE ADDRESS IS IN QUESTION; the \
                 prologue signature is not, and must not be \"fixed\""
            ),
            Self::PrologueMismatch {
                name,
                address,
                expected,
                actual,
            } => write!(
                f,
                "{name} @0x{address:x}: prologue mismatch (got {actual:02x?}, want \
                 {expected:02x?}) -- refusing to hook; this is not the 2.7.2.0 image these \
                 addresses were verified against"
            ),
        }
    }
}

impl std::error::Error for SeamError {}

/// How many times [`call_target`] may write its refusal line, per process: once per seam. Its
/// caller `inject_pins` runs on every world entry, so an unlatched line grows with playtime (one
/// session once wrote 339,764 copies of a refusal). Not `#[cfg(windows)]`, so host tests can bound
/// it.
pub const CALL_REFUSAL_LOG_LIMIT: usize = ALL_SEAMS.len();
#[cfg(windows)]
static CALL_REFUSAL_LOGS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// The address to call for `seam` on the running build, or `None` after logging why not (capped by
/// [`CALL_REFUSAL_LOG_LIMIT`]). Uses `resolve_game_address`, which checks only the build: enough to
/// call a function, not to detour it ([`verify_seam`] uses the detour allowlist).
#[cfg(windows)]
#[must_use]
pub fn call_target(base: usize, seam: &MapSeam) -> Option<usize> {
    let resolved = er_game_base::game_build::resolve_game_address(base + seam.rva, seam.name);
    if resolved.is_none()
        && CALL_REFUSAL_LOGS.fetch_add(1, core::sync::atomic::Ordering::SeqCst)
            < CALL_REFUSAL_LOG_LIMIT
    {
        crate::standalone_log(format_args!(
            "map-inject: REFUSED -- {} (2.7.2.0 rva 0x{:x}) is not callable on the running build \
             ({}); it will NOT be called, so the map-pin surface is inert this session. The \
             ADDRESS was measured on 2.7.2.0 -- re-measure the function rather than removing the \
             guard. This line is logged at most {CALL_REFUSAL_LOG_LIMIT} times per process",
            seam.name,
            seam.rva,
            er_game_base::game_build::describe_build(),
        ));
    }
    resolved
}

#[cfg(windows)]
/// Resolve a seam to a live address, refusing when the running build is not 2.7.2.0 or when the
/// bytes there are not what we reversed. The build gate runs before the byte check, so a moved
/// address reports [`SeamError::RefusedForBuild`], not a mismatch. Uses `resolve_detour_address`
/// because every caller installs a detour (weaker addresses carrying detours killed a boot on
/// 2026-08-29). Returns `base + seam.rva`.
///
/// # Safety
///
/// Reads live process memory through the repo's fault-tolerant primitive, so an unmapped
/// address yields [`SeamError::Unreadable`] rather than a fault.
pub unsafe fn verify_seam(seam: &MapSeam) -> Result<usize, SeamError> {
    let base = er_game_base::mem::game_module_base().map_err(SeamError::ModuleBase)?;
    let Some(address) =
        er_game_base::game_build::resolve_detour_address(base + seam.rva, seam.name)
    else {
        return Err(SeamError::RefusedForBuild {
            name: seam.name,
            address: base + seam.rva,
            build: er_game_base::game_build::describe_build(),
        });
    };
    let mut actual = vec![0_u8; seam.prologue.len()];
    if !unsafe { er_game_base::mem::read_bytes(address, &mut actual) } {
        return Err(SeamError::Unreadable {
            name: seam.name,
            address,
        });
    }
    if actual != seam.prologue {
        return Err(SeamError::PrologueMismatch {
            name: seam.name,
            address,
            expected: seam.prologue.to_vec(),
            actual,
        });
    }
    Ok(base + seam.rva)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seam_carries_a_prologue_and_a_plausible_rva() {
        for seam in ALL_SEAMS {
            assert!(!seam.prologue.is_empty(), "{}", seam.name);
            // A signature shorter than the 14 bytes an absolute-jmp patch clobbers is still
            // useful for drift detection, but an empty or 1-byte one would match everything.
            assert!(
                seam.prologue.len() >= 8,
                "{} signature too short",
                seam.name
            );
            assert!(seam.rva > 0x1000, "{} rva looks like an offset", seam.name);
            assert!(seam.rva < 0x300_0000, "{} rva outside the image", seam.name);
        }
    }

    #[test]
    fn seam_rvas_reconstruct_the_byte_checked_vas() {
        // Guards against a transcription slip turning a verified 2.7.2.0 VA into a crash-hook.
        for (seam, va) in [
            (WORLDMAP_VIEWMODEL_CTOR, 0x1_4088_6a50_usize),
            (WARP_JOB_ASSEMBLER, 0x1_407a_1820),
            (BONFIRE_WARP_TAB_LOOKUP, 0x1_40d2_9200),
            (BONFIRE_WARP_SUBCATEGORY_LOOKUP, 0x1_40d2_9090),
            (BONFIRE_WARP_PARAM_LOOKUP, 0x1_40d2_8aa0),
            (GET_BONFIRE_ENTITY_ID, 0x1_40d2_84c0),
            (WORLDMAP_PIN_ROW_COPY_CTOR, 0x1_4088_7370),
            (WORLDMAP_PIN_ROW_CTOR, 0x1_4088_cc50),
            (WORLDMAP_PIN_ROW_DTOR, 0x1_4088_cf60),
            (WORLDMAP_PIN_LIST_GROW, 0x1_4088_9f40),
            (WORLDMAP_ROW_FILTER, 0x1_4088_d2f0),
            (CONVERT_MSB_COORDS_TO_MAP_COORDS, 0x1_4087_75e0),
            (WORLDMAP_NATIVE_MARKER_BUILD, 0x1_409c_7e30),
            (WORLDMAP_PIN_TOGGLE_SETTER, 0x1_4088_8a20),
        ] {
            assert_eq!(seam.verified_va(), va, "{}", seam.name);
        }
    }

    #[test]
    fn no_seam_silently_exceeds_the_union_dispatchers_argument_count() {
        for seam in ALL_SEAMS {
            assert!(
                seam.fits_union_dispatcher(),
                "{} takes {} args and needs its own typed MhHook, not the union",
                seam.name,
                seam.arg_count
            );
        }
    }

    #[test]
    fn the_three_param_lookups_share_a_prologue_so_only_the_rva_tells_them_apart() {
        assert_eq!(
            BONFIRE_WARP_TAB_LOOKUP.prologue,
            BONFIRE_WARP_SUBCATEGORY_LOOKUP.prologue
        );
        assert_eq!(
            BONFIRE_WARP_TAB_LOOKUP.prologue,
            BONFIRE_WARP_PARAM_LOOKUP.prologue
        );
        assert_ne!(
            BONFIRE_WARP_TAB_LOOKUP.rva,
            BONFIRE_WARP_SUBCATEGORY_LOOKUP.rva
        );
        assert_ne!(BONFIRE_WARP_TAB_LOOKUP.rva, BONFIRE_WARP_PARAM_LOOKUP.rva);
    }

    #[test]
    fn the_call_refusal_line_is_bounded_and_every_seam_still_gets_to_speak() {
        // `const {}` for `clippy::assertions_on_constants`, which fires only on the Windows target.
        const {
            assert!(
                CALL_REFUSAL_LOG_LIMIT > 0,
                "a zero cap silences the refusal entirely, which is the opposite failure"
            );
            assert!(
                CALL_REFUSAL_LOG_LIMIT <= ALL_SEAMS.len(),
                "the cap must not exceed one refusal line per seam"
            );
        }
    }

    #[test]
    fn seam_names_are_unique_so_a_refusal_line_is_unambiguous() {
        for (index, seam) in ALL_SEAMS.iter().enumerate() {
            for other in &ALL_SEAMS[index + 1..] {
                assert_ne!(seam.name, other.name);
            }
        }
    }

    #[test]
    fn a_mismatch_error_shows_both_byte_strings_and_refuses_rather_than_claiming_success() {
        let error = SeamError::PrologueMismatch {
            name: "example",
            address: 0x1_4088_6a50,
            expected: vec![0x48, 0x8b],
            actual: vec![0xcc, 0xcc],
        };
        let rendered = error.to_string();
        assert!(rendered.contains("refusing to hook"), "{rendered}");
        assert!(rendered.contains("cc"), "{rendered}");
        assert!(rendered.contains("48"), "{rendered}");
    }

    #[test]
    fn a_refused_address_is_not_reported_as_a_byte_mismatch() {
        // The two failures need opposite fixes, so they must not share wording.
        let refused = SeamError::RefusedForBuild {
            name: "example",
            address: 0x1_4088_6a50,
            build: "game FileVersion 2.7.3.0 (this build supports 2.7.2.0)".to_owned(),
        }
        .to_string();
        assert!(refused.contains("refused as a detour target"), "{refused}");
        assert!(refused.contains("THE ADDRESS IS IN QUESTION"), "{refused}");
        assert!(refused.contains("2.7.3.0"), "{refused}");
        assert!(refused.contains("140886a50"), "{refused}");
        assert!(!refused.contains("prologue mismatch"), "{refused}");

        let mismatch = SeamError::PrologueMismatch {
            name: "example",
            address: 0x1_4088_6a50,
            expected: vec![0x48, 0x8b],
            actual: vec![0x40, 0x53],
        }
        .to_string();
        assert!(mismatch.contains("prologue mismatch"), "{mismatch}");
        assert!(mismatch.contains("140886a50"), "{mismatch}");
    }

    #[test]
    fn every_seam_error_refuses_rather_than_reporting_a_partial_success() {
        for error in [
            SeamError::ModuleBase("no module".to_owned()),
            SeamError::Unreadable {
                name: "example",
                address: 0x1_4088_6a50,
            },
            SeamError::RefusedForBuild {
                name: "example",
                address: 0x1_4088_6a50,
                build: "unreadable".to_owned(),
            },
            SeamError::PrologueMismatch {
                name: "example",
                address: 0x1_4088_6a50,
                expected: vec![0x48],
                actual: vec![0xcc],
            },
        ] {
            let rendered = error.to_string();
            assert!(!rendered.is_empty(), "{error:?}");
            assert!(!rendered.contains("hooked"), "{rendered}");
        }
    }
}
