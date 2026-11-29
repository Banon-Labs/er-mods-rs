//! `CS::PlayerGameData` / `CS::GameDataMan` typed offsets, bound to the upstream `eldenring`
//! layout via `offset_of!`.

use eldenring::cs::{GameDataMan, PlayerGameData};

/// The all-player save data GameDataMan singleton slot: `GameDataMan* = *(base + 0x3d64fb8)`;
/// PlayerGameData hangs off it at +0x08: fromsoftware-rs (`GameDataMan::main_player_game_data`)
/// and the binary's `mov reg,[rip->GameDataMan]; mov reg,[rax+0x8]; test; je` accessor sites,
/// validated on 1.16.2 against a live level-9 character (stats [15,10,11,14,13,9,9,7]).
/// GameDataMan -> PlayerGameData (the active/main player's save data) sub-object pointer.
pub const GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET: usize =
    core::mem::offset_of!(GameDataMan, main_player_game_data);
/// Also pinned to the game's instructions, since the binding's `unkNN` names are unreliable:
/// `CS::GameDataMan::~GameDataMan` (1.16.2 0x140254d40; 1.17 and 2.7.2.0 0x140254d10, 1103 bytes)
/// aligns 359/359 with 0x8 among its held offsets, and Ghidra's 1.16.2 type names it
/// `mainPlayerGameData`. `check-object-field-offsets.py` matches `PlayerGameData` only, so it does
/// not cover this one.
const _: () = assert!(GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET == 0x08);

pub const PGD_CURRENT_MAX_HP_14_OFFSET: usize =
    core::mem::offset_of!(PlayerGameData, current_max_hp);

pub const PGD_CURRENT_MAX_FP_20_OFFSET: usize =
    core::mem::offset_of!(PlayerGameData, current_max_fp);

pub const PGD_CURRENT_MAX_STAMINA_30_OFFSET: usize =
    core::mem::offset_of!(PlayerGameData, current_max_stamina);

pub const PGD_LEVEL_68_OFFSET: usize = core::mem::offset_of!(PlayerGameData, level);

pub const PGD_GENDER_BE_OFFSET: usize = core::mem::offset_of!(PlayerGameData, gender);

// The character-name layout lives in er-game-base; re-exported under the existing names.
pub use er_game_base::pgd::{PGD_NAME_9C_OFFSET, PGD_NAME_LEN_U16};

pub const PGD_STAT_BASE_3C_OFFSET: usize = core::mem::offset_of!(PlayerGameData, vigor);

/// `matching_weapon_level` -- the character's highest weapon upgrade level, maintained by the game
/// for multiplayer matchmaking. Raw `+0..=+25`, not a bucket: `CS::ChrIns::
/// CheckWeaponLevelMismatch` (`0x140691030`) guards it with `< 0x1a`, clamps to `0x19`, then feeds
/// it to the `GetMatchingWeaponLevelUpper*` param lookups that bucket it.
pub const PGD_MATCHING_WEAPON_LEVEL_E2_OFFSET: usize =
    core::mem::offset_of!(PlayerGameData, matching_weapon_level);

/// Guards against an upstream layout change: the Ghidra 1.16.2 dump has `matchmakingWeaponLevel` at
/// `PlayerGameData+0xe2`.
const _: () = assert!(PGD_MATCHING_WEAPON_LEVEL_E2_OFFSET == 0xe2);

/// Highest value the field can legitimately hold: standard armaments reinforce `+0..=+25` (somber
/// `+0..=+10`), and `CS::ChrIns::CheckWeaponLevelMismatch` itself guards the byte with `< 0x1a`
/// before using it. Above it the value is reported unknown. `er_save_loader::stats` applies the
/// same bound to the serialized copy.
pub const PGD_MATCHING_WEAPON_LEVEL_MAX: u8 = 25;
