//! Publish this host's current map on its own Steam lobby, so invaders can ask for a location
//! instead of sampling and rejecting.
//!
//! Filtering after the match (see [`crate::local_invasion_filter`]) is unbounded rejection
//! sampling: a query returned 13 hosts in one bracket (2026-08-06), and each rejection costs a full
//! negotiation. Narrowing the query removes the sampling. Seamless itself attaches five filters to
//! its lobby-list request, each a key some host published. Measured on 1.9.9:
//!
//! ```text
//!   AddRequestLobbyListStringFilter("lobby_breakin_lobby_ykssr_199_6",       "true")
//!   AddRequestLobbyListStringFilter("matchmaking_breakin_lobby_ykssr_199_6", "4_3")
//!   AddRequestLobbyListStringFilter("lobby_type", "yknx3_seamless_master_lobby")
//!   AddRequestLobbyListNumericalFilter("ykssr_dlc", 1)
//!   AddRequestLobbyListStringFilter("lobby_key", "<sha256>")
//! ```
//!
//! The key names above are 1.9.9's. 2.0.x hashes its key names: of a host's nine published keys
//! (read back live 2026-09-15) only `lobby_key` and `ykssr_dlc` are plain, and
//! `yknx3_seamless_master_lobby` sits under a 64-character hex key. So match the value, never the
//! key.
//!
//! None of them carries the host's location. Only a lobby's owner may call `SetLobbyData`, so the
//! host must run this DLL.
//!
//! # Why publishing here is safe for everyone else
//!
//! A lobby lacking a filtered key is excluded from results (13 lobbies went to 0 when one filter on
//! an unpublished key was added, twice, 2026-08-06). A vanilla invader never filters on our key, so
//! publishing it changes nothing for them; `lobby_type` is never written or filtered on here, and
//! `lobby_key` is written only through the opt-in `dll_users_only` pool substitution. The cost
//! falls only on an invader who opts in to filtering. [`seamless_match_key`] reads `lobby_key` so
//! `lobby_preflight::send_query` counts only the population Seamless's search can return.
//!
//! # Republishing
//!
//! Seamless writes its whole advertisement once, at `CreateLobby` (7 `SetLobbyData` calls, none
//! afterwards, even across a Dried Finger use), so [`publish_current_map`] re-publishes whenever
//! the block changes.
//!
//! # Hooks: three, patched in Steam's vtable, all called by `ersc.dll`
//!
//! `SetLobbyData`, `AddRequestLobbyListStringFilter` and `RequestLobbyList`, in
//! `steamclient64.dll`'s interface vtable (ersc is Themida-protected; Steam's interface is ordinary
//! code). The caller of all three is Seamless: `ersc+0xab740` builds the lobby key and publishes it
//! through the `SetLobbyData` slot at `ersc+0xac57d`, and `ersc+0x154230` issues five
//! `AddRequestLobbyListStringFilter` calls then two `RequestLobbyList`. So each raises the
//! re-entrancy scope that stops this DLL calling back into `ersc.dll`.
//!
//! The `SetLobbyData` observer is read-only; it exists because the advertisement lobby cannot be
//! derived from the session struct (see `SESSION_LOBBY_ID_OFFSET`). `RequestLobbyList` is detoured
//! because hunt mode's filter must land after Seamless's last `AddRequestLobbyList*`.

use er_invasion_warp_core::invasion_warp::BlockKey;

/// The lobby key this DLL publishes the host's current map under, namespaced apart from
/// Seamless's `lobby_*` / `ykssr_*` / `matchmaking_*`.
pub const LOBBY_MAP_KEY: &str = "er_invasion_warp_map";

/// The second key this host publishes: which multiplayer effects are active on it (whether an
/// invader can get in at all). Separate from the map key because it changes on item use, not on a
/// loading screen, and a Steam string filter tests one whole value. The value is a comma-separated
/// list of effect names (not build-specific ids), or `none`.
pub const LOBBY_HOST_EFFECTS_KEY: &str = "er_invasion_warp_effects";

/// Its value when nothing this module knows about is active; published so that an absent key
/// means "not running this DLL" rather than "no effects".
pub const LOBBY_HOST_EFFECTS_NONE: &str = "none";

/// `ISteamMatchmaking::SetLobbyData` -- vtable slot 20. Static RE of `ersc.dll` emits it as
/// `call qword [rax+0xa0]` (0xa0 / 8 == 20), and a live capture of that slot showed
/// `(this, lobbyId, "lobby_type", "yknx3_seamless_master_lobby")`.
pub const SET_LOBBY_DATA_SLOT: usize = 20;

/// The exported accessor that hands out `ISteamMatchmaking`: the same process-wide singleton
/// Seamless obtained at startup (it then calls vtable slots directly).
pub const MATCHMAKING_ACCESSOR: &str = "SteamAPI_SteamMatchmaking_v009\0";

/// Offset of a lobby `CSteamID` within Seamless's session object. Not the advertisement lobby,
/// which is why publishing no longer uses it. Captured live 2026-08-06, seconds apart:
///
/// ```text
///   ersc SetLobbyData -> 0x186000016d46abe   lobby_type, lobby_key, lobby_preferences, …
///   our publish       -> 0x186000016d0061f   er_invasion_warp_map
/// ```
///
/// Seamless builds a fresh advertisement lobby each time the world opens to invaders; this field
/// lags on the previous one. Publishing watches Seamless declare its advertisement instead
/// (`live::advertisement_lobby`).
pub const SESSION_LOBBY_ID_OFFSET: usize = 0x178;

/// `ISteamMatchmaking::GetLobbyData` -- vtable slot 19. Read only, which is why it may name a
/// Seamless key: reading changes nothing for other players.
pub const GET_LOBBY_DATA_SLOT: usize = 19;

/// `ISteamMatchmaking::GetLobbyOwner` -- vtable slot 35. `SetLobbyData` persists only for the
/// owner; a non-owner write returns `true`, lands in the local copy, and is then replaced by the
/// server's. Measured 2026-08-06 in one session, same code, two lobbies:
///
/// ```text
///   0x186000016b32b26  owner == us          -> er_invasion_warp_map = "m35_00_00_00"  persisted
///   0x18600001692080e  owner == 0x…12fd097f6 -> er_invasion_warp_map = ""             evaporated
/// ```
///
/// The second lobby carried the [`ADVERTISEMENT_MARKER_VALUE`] too: it was someone else's genuine
/// advertisement.
pub const GET_LOBBY_OWNER_SLOT: usize = 35;

/// `ISteamUser::GetSteamID` -- vtable slot 2, for the other half of the ownership comparison.
pub const USER_GET_STEAM_ID_SLOT: usize = 2;

/// The exported accessor for `ISteamUser` (`v021` on this build). A miss refuses publishing.
pub const USER_ACCESSOR: &str = "SteamAPI_SteamUser_v021\0";

/// `ISteamFriends* SteamAPI_SteamFriends_v017(void)`.
pub const FRIENDS_ACCESSOR: &str = "SteamAPI_SteamFriends_v017\0";
/// `const char *SteamAPI_ISteamFriends_GetFriendPersonaName(ISteamFriends*, CSteamID)`. The flat
/// export (Valve's maintained ABI) rather than a version-specific vtable slot. Verified live: both
/// exports present in `steam_api64.dll`, and it named the two hosts caught in `session+0x1d8`.
pub const FRIENDS_PERSONA_NAME: &str = "SteamAPI_ISteamFriends_GetFriendPersonaName\0";
/// `bool RequestUserInformation(ISteamFriends*, CSteamID, bool nameOnly)`. True when Steam had to
/// go and ask; measured false for both hosts, since joining their lobby makes Steam fetch them.
pub const FRIENDS_REQUEST_USER_INFORMATION: &str =
    "SteamAPI_ISteamFriends_RequestUserInformation\0";
/// `const char *SteamAPI_ISteamFriends_GetPersonaName(ISteamFriends*)` -- the local user's name,
/// used only to prove the export chain behind [`FRIENDS_PERSONA_NAME`] without an invasion.
pub const FRIENDS_LOCAL_PERSONA_NAME: &str = "SteamAPI_ISteamFriends_GetPersonaName\0";

/// The key Seamless 1.9.9 filed its advertisement marker under. 2.0.x hashes key names, so nothing
/// matches on this: the value identifies the advertisement, and the key is captured from the write.
pub const ADVERTISEMENT_MARKER_KEY: &str = "lobby_type\0";
/// The value [`ADVERTISEMENT_MARKER_KEY`] carries on the advertisement lobby.
pub const ADVERTISEMENT_MARKER_VALUE: &str = "yknx3_seamless_master_lobby";

/// How the block id is spelled on the wire: the engine's own debug spelling (`m60_51_36_00`),
/// which both sides must format identically for an equality filter to match.
#[must_use]
pub fn map_value(block: BlockKey) -> String {
    block.to_string()
}

/// What to publish now, given what was last published; `None` when already correct. An
/// unresolvable block publishes nothing rather than clearing the key, which would hide a reachable
/// host.
#[must_use]
pub fn pending_publish(current: Option<BlockKey>, last_published: Option<&str>) -> Option<String> {
    let value = map_value(current?);
    if last_published == Some(value.as_str()) {
        return None;
    }
    Some(value)
}

/// `ISteamMatchmaking::RequestLobbyList` -- vtable slot 4. Filters accumulate and are consumed by
/// this call; injecting one filter in its prologue took a 13-lobby result set to 0, twice
/// (2026-08-06).
pub const REQUEST_LOBBY_LIST_SLOT: usize = 4;

/// `ISteamMatchmaking::AddRequestLobbyListStringFilter` -- vtable slot 5.
pub const ADD_STRING_FILTER_SLOT: usize = 5;

/// Which single location hunt mode should ask Steam for. A Steam string filter tests one value
/// with no or, and Seamless's filters and together, so two places would match nobody.
///
/// * one wanted block  -> that one
/// * several wanted    -> `None`
/// * none marked       -> where the player is standing ("invade locally")
///
/// Exclusions beat marks, as in [`LocalInvasionConfig::judge`].
#[must_use]
pub fn hunt_filter_value(
    enabled: bool,
    marked_blocks: &[u32],
    excluded_blocks: &[u32],
    current: Option<BlockKey>,
) -> Option<String> {
    if !enabled {
        return None;
    }
    let wanted: Vec<u32> = marked_blocks
        .iter()
        .copied()
        .filter(|block| !excluded_blocks.contains(block))
        .collect();
    match wanted.as_slice() {
        [] => current
            .filter(|here| !excluded_blocks.contains(&here.raw()))
            .map(map_value),
        [only] => Some(map_value(BlockKey::from_raw(*only))),
        _ => None,
    }
}

/// Why hunt mode is not filtering, in words a user can act on; separates "cannot express that"
/// from "off", which [`hunt_filter_value`]'s `None` conflates.
#[must_use]
pub fn hunt_refusal(
    enabled: bool,
    marked_blocks: &[u32],
    excluded_blocks: &[u32],
    current: Option<BlockKey>,
) -> Option<&'static str> {
    if !enabled {
        return None;
    }
    // Same exclusion pass as `hunt_filter_value`.
    let wanted: Vec<u32> = marked_blocks
        .iter()
        .copied()
        .filter(|block| !excluded_blocks.contains(block))
        .collect();
    match wanted.as_slice() {
        [] if marked_blocks.is_empty()
            && current.is_some_and(|here| excluded_blocks.contains(&here.raw())) =>
        {
            Some(
                "hunt: the location you are standing in is EXCLUDED, and nothing else is marked -- \
                 there is no place to ask Steam for. Searching unfiltered; mark somewhere with \
                 Insert, or un-exclude here",
            )
        }
        [] if !marked_blocks.is_empty() => Some(
            "hunt: every marked location is also excluded, so there is nothing left to ask Steam \
             for -- searching unfiltered. An exclusion beats a mark",
        ),
        [] if current.is_none() => Some(
            "hunt: no marked location and your own block is unreadable, so there is nothing to ask \
             Steam for -- searching unfiltered",
        ),
        [_, _, ..] => Some(
            "hunt: more than one location is marked, and a Steam filter tests ONE value with no OR \
             -- asking for several would match nobody. Mark exactly one, or leave hunt off and let \
             the reject filter handle it",
        ),
        _ => None,
    }
}

/// The live half: resolve Steam, read where we are, and write the key if it changed.
#[cfg(windows)]
mod live {
    use super::{
        ADD_STRING_FILTER_SLOT, ADVERTISEMENT_MARKER_VALUE, FRIENDS_ACCESSOR,
        FRIENDS_LOCAL_PERSONA_NAME, FRIENDS_PERSONA_NAME, FRIENDS_REQUEST_USER_INFORMATION,
        GET_LOBBY_DATA_SLOT, GET_LOBBY_OWNER_SLOT, LOBBY_HOST_EFFECTS_KEY, LOBBY_MAP_KEY,
        MATCHMAKING_ACCESSOR, REQUEST_LOBBY_LIST_SLOT, SET_LOBBY_DATA_SLOT, USER_ACCESSOR,
        USER_GET_STEAM_ID_SLOT, hunt_filter_value, hunt_refusal, map_value, pending_publish,
    };
    use er_invasion_warp_core::invasion_warp::BlockKey;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const u8) -> isize;
        fn GetProcAddress(module: isize, name: *const u8) -> usize;
    }

    /// `ISteamMatchmaking* SteamAPI_SteamMatchmaking_v009(void)`.
    type MatchmakingAccessor = unsafe extern "system" fn() -> usize;
    /// `bool SetLobbyData(this, CSteamID lobby, const char *key, const char *value)`. The
    /// `CSteamID` is an 8-byte POD passed by value.
    type SetLobbyDataFn = unsafe extern "system" fn(usize, u64, *const u8, *const u8) -> bool;
    /// `CSteamID GetLobbyOwner(this, CSteamID lobby)` -- returned through a hidden sret pointer
    /// (declared `-> u64` it faulted on `0xbeef`).
    type GetLobbyOwnerFn = unsafe extern "system" fn(usize, *mut u64, u64) -> usize;
    /// `CSteamID GetSteamID(this)` on `ISteamUser` -- same sret convention.
    type GetSteamIdFn = unsafe extern "system" fn(usize, *mut u64) -> usize;
    /// `const char *GetFriendPersonaName(ISteamFriends*, CSteamID)`, the flat export (pointer
    /// return in `rax`, no sret).
    type GetFriendPersonaNameFn = unsafe extern "system" fn(usize, u64) -> *const u8;
    /// `bool RequestUserInformation(ISteamFriends*, CSteamID, bool nameOnly)`, the flat export.
    type RequestUserInformationFn = unsafe extern "system" fn(usize, u64, bool) -> bool;
    /// `const char *GetPersonaName(ISteamFriends*)` -- the local user, so no id argument.
    type GetLocalPersonaNameFn = unsafe extern "system" fn(usize) -> *const u8;

    /// Whether [`report_persona_plumbing_once`] has already spoken.
    static PERSONA_PLUMBING_SAID: AtomicBool = AtomicBool::new(false);

    /// Copy a NUL-terminated string Steam owns (and reuses), bounded above the maximum persona
    /// length.
    fn read_c_string(at: usize) -> Option<String> {
        if at == 0 {
            return None;
        }
        let mut bytes = Vec::with_capacity(64);
        for index in 0..128_usize {
            let byte = unsafe { er_game_base::mem::safe_read_u8(at + index) }?;
            if byte == 0 {
                break;
            }
            bytes.push(byte);
        }
        String::from_utf8(bytes)
            .ok()
            .filter(|name| !name.is_empty())
    }
    /// `const char *GetLobbyData(this, CSteamID lobby, const char *key)` -- Read only.
    type GetLobbyDataFn = unsafe extern "system" fn(usize, u64, *const u8) -> *const i8;

    /// Cached interface pointer (a process-wide singleton).
    static MATCHMAKING: AtomicUsize = AtomicUsize::new(0);
    /// What this host last told the world, so an unchanged map costs nothing.
    static LAST_PUBLISHED: Mutex<Option<String>> = Mutex::new(None);
    static PUBLISHES: AtomicUsize = AtomicUsize::new(0);
    static REFUSALS: AtomicUsize = AtomicUsize::new(0);
    /// Latches the "no advertisement lobby" line, which the tick would otherwise repeat forever.
    static NO_ADVERTISEMENT_SAID: AtomicBool = AtomicBool::new(false);

    /// What this host has advertised, and how often it could not: `(published, refused)`, for the
    /// heartbeat. `published` zero while hosting means location-filtering invaders cannot see it.
    #[must_use]
    pub fn tallies() -> (usize, usize) {
        (
            PUBLISHES.load(Ordering::SeqCst),
            REFUSALS.load(Ordering::SeqCst),
        )
    }

    /// The key Seamless filed its advertisement marker under on this build, for the pre-flight
    /// query. 2.0.x hashes key names per build (2026-09-16, 31 live advertisements: 30 under
    /// `700f7f50..76`, one older build under plain `lobby_type`). `None` until Seamless declares an
    /// advertisement in this process; the caller then queries without the pair.
    pub fn advertisement_key() -> Option<Vec<u8>> {
        ADVERTISEMENT_KEY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The matchmaking interface, for a caller that issues its own query.
    pub fn matchmaking_interface() -> Option<usize> {
        matchmaking()
    }

    fn matchmaking() -> Option<usize> {
        let cached = MATCHMAKING.load(Ordering::SeqCst);
        if cached != 0 {
            return Some(cached);
        }
        let module = unsafe { GetModuleHandleA(c"steam_api64.dll".as_ptr().cast()) };
        if module == 0 {
            return None;
        }
        let accessor = unsafe { GetProcAddress(module, MATCHMAKING_ACCESSOR.as_ptr()) };
        if accessor == 0 {
            return None;
        }
        let iface = unsafe { core::mem::transmute::<usize, MatchmakingAccessor>(accessor)() };
        if iface == 0 {
            return None;
        }
        MATCHMAKING.store(iface, Ordering::SeqCst);
        Some(iface)
    }

    /// `SetLobbyData` off the interface's vtable, the way Seamless reaches it.
    fn set_lobby_data(iface: usize) -> Option<SetLobbyDataFn> {
        let vtable = unsafe { er_game_base::mem::safe_read_usize(iface) }?;
        let slot = unsafe {
            er_game_base::mem::safe_read_usize(vtable + SET_LOBBY_DATA_SLOT * size_of::<usize>())
        }?;
        (slot != 0).then(|| unsafe { core::mem::transmute::<usize, SetLobbyDataFn>(slot) })
    }

    /// The last block the game task saw, for readers on other threads: `current_block_id` answers
    /// on the game task but not inside the lobby-query detour on Steam's thread (run
    /// br-20260917-000642-f680, `decision=no_centre` while the heartbeat read `0x3c343500`). Zero
    /// means never read; the engine uses no zero block id.
    static LAST_BLOCK: AtomicU32 = AtomicU32::new(0);

    /// Record the block for readers that cannot ask the engine themselves. Game task only.
    pub fn note_current_block() {
        let Ok(base) = er_game_base::mem::game_module_base() else {
            return;
        };
        // SAFETY: game task thread, which is the contract `current_block_id` states.
        if let Some(raw) = unsafe { er_invasion_warp_core::warp::current_block_id(base) } {
            LAST_BLOCK.store(raw, Ordering::SeqCst);
        }
    }

    /// The tile the player is standing in, engine-first with the per-tick cache behind it. Shared
    /// with `lobby_preflight` so both modules give one answer on a boundary frame.
    pub fn current_block() -> Option<BlockKey> {
        if let Ok(base) = er_game_base::mem::game_module_base()
            && let Some(raw) = unsafe { er_invasion_warp_core::warp::current_block_id(base) }
        {
            LAST_BLOCK.store(raw, Ordering::SeqCst);
            return Some(BlockKey::from_raw(raw));
        }
        let cached = LAST_BLOCK.load(Ordering::SeqCst);
        (cached != 0).then(|| BlockKey::from_raw(cached))
    }

    /// Do we own this lobby? Only an owner's `SetLobbyData` survives the server. `None` (could not
    /// answer) must be treated as "not ours".
    fn we_own(iface: usize, lobby: u64) -> Option<bool> {
        let owner = lobby_owner(iface, lobby)?;
        let me = local_steam_id()?;
        Some(owner != 0 && owner == me)
    }

    /// `GetLobbyOwner`, called through the sret convention (see `GetLobbyOwnerFn`).
    fn lobby_owner(iface: usize, lobby: u64) -> Option<u64> {
        let vtable = unsafe { er_game_base::mem::safe_read_usize(iface) }?;
        let slot = unsafe {
            er_game_base::mem::safe_read_usize(vtable + GET_LOBBY_OWNER_SLOT * size_of::<usize>())
        }?;
        if slot == 0 {
            return None;
        }
        let get = unsafe { core::mem::transmute::<usize, GetLobbyOwnerFn>(slot) };
        let mut out: u64 = 0;
        unsafe { get(iface, &raw mut out, lobby) };
        Some(out)
    }

    /// This client's own `CSteamID`, via `ISteamUser::GetSteamID` -- same sret convention.
    fn local_steam_id() -> Option<u64> {
        let module = unsafe { GetModuleHandleA(c"steam_api64.dll".as_ptr().cast()) };
        if module == 0 {
            return None;
        }
        let accessor = unsafe { GetProcAddress(module, USER_ACCESSOR.as_ptr()) };
        if accessor == 0 {
            return None;
        }
        let user = unsafe { core::mem::transmute::<usize, MatchmakingAccessor>(accessor)() };
        if user == 0 {
            return None;
        }
        let vtable = unsafe { er_game_base::mem::safe_read_usize(user) }?;
        let slot = unsafe {
            er_game_base::mem::safe_read_usize(vtable + USER_GET_STEAM_ID_SLOT * size_of::<usize>())
        }?;
        if slot == 0 {
            return None;
        }
        let get = unsafe { core::mem::transmute::<usize, GetSteamIdFn>(slot) };
        let mut out: u64 = 0;
        unsafe { get(user, &raw mut out) };
        (out != 0).then_some(out)
    }

    /// Said once: whether the Steam name lookup is wired up at all. The local persona needs no id,
    /// so this line separates an export-chain problem from a bad `session+0x1d8` id.
    pub fn report_persona_plumbing_once() {
        if PERSONA_PLUMBING_SAID.swap(true, Ordering::SeqCst) {
            return;
        }
        let module = unsafe { GetModuleHandleA(c"steam_api64.dll".as_ptr().cast()) };
        if module == 0 {
            crate::standalone_log(format_args!(
                "local-invasion: steam_api64.dll is not loaded, so no invasion can be attributed \
                 to a Steam name"
            ));
            return;
        }
        let accessor = unsafe { GetProcAddress(module, FRIENDS_ACCESSOR.as_ptr()) };
        let by_id = unsafe { GetProcAddress(module, FRIENDS_PERSONA_NAME.as_ptr()) };
        let local = unsafe { GetProcAddress(module, FRIENDS_LOCAL_PERSONA_NAME.as_ptr()) };
        if accessor == 0 || by_id == 0 || local == 0 {
            crate::standalone_log(format_args!(
                "local-invasion: steam_api64.dll is loaded but the name exports are not all there \
                 (accessor={accessor:#x} by_id={by_id:#x} local={local:#x}) -- hosts will be \
                 announced without a name"
            ));
            return;
        }
        let friends = unsafe { core::mem::transmute::<usize, MatchmakingAccessor>(accessor)() };
        if friends == 0 {
            crate::standalone_log(format_args!(
                "local-invasion: `SteamAPI_SteamFriends_v017` returned null -- the Steam API is \
                 not initialised in this process, so no host can be named"
            ));
            return;
        }
        let get = unsafe { core::mem::transmute::<usize, GetLocalPersonaNameFn>(local) };
        let text = unsafe { get(friends) };
        let name = read_c_string(text as usize).unwrap_or_else(|| "<unreadable>".to_owned());
        crate::standalone_log(format_args!(
            "local-invasion: the Steam name lookup is wired up -- this client is \"{name}\". A \
             host that still goes unnamed after this line is an id that did not read, not a \
             missing export."
        ));
    }

    /// The Steam persona name behind a `CSteamID`, or `None`. `GetFriendPersonaName` reads a local
    /// cache Steam fills for lobby members (no friendship needed, non-blocking).
    /// `RequestUserInformation` is asked first: true means the cache is cold and the name would
    /// arrive through a callback this DLL does not pump. Exercised live; see
    /// [`FRIENDS_PERSONA_NAME`].
    pub fn persona_name(id: u64) -> Option<String> {
        if id == 0 {
            return None;
        }
        let module = unsafe { GetModuleHandleA(c"steam_api64.dll".as_ptr().cast()) };
        if module == 0 {
            return None;
        }
        let accessor = unsafe { GetProcAddress(module, FRIENDS_ACCESSOR.as_ptr()) };
        let get_name = unsafe { GetProcAddress(module, FRIENDS_PERSONA_NAME.as_ptr()) };
        if accessor == 0 || get_name == 0 {
            return None;
        }
        let friends = unsafe { core::mem::transmute::<usize, MatchmakingAccessor>(accessor)() };
        if friends == 0 {
            return None;
        }
        let request = unsafe { GetProcAddress(module, FRIENDS_REQUEST_USER_INFORMATION.as_ptr()) };
        if request != 0 {
            let ask = unsafe { core::mem::transmute::<usize, RequestUserInformationFn>(request) };
            // True: Steam is fetching now, so there is no name this frame.
            if unsafe { ask(friends, id, true) } {
                return None;
            }
        }
        let get = unsafe { core::mem::transmute::<usize, GetFriendPersonaNameFn>(get_name) };
        let text = unsafe { get(friends, id) };
        if text.is_null() {
            return None;
        }
        let name = read_c_string(text as usize)?;
        // `[unknown]` is Steam's placeholder for an id it cannot name.
        (!name.is_empty() && name != "[unknown]").then_some(name)
    }

    /// Read our key back off the lobby, so a publish is only counted when the value is there
    /// (`SetLobbyData` returns `true` for a non-owner write that then vanishes).
    fn published_value(iface: usize, lobby: u64, key_name: &str) -> Option<String> {
        let read = get_lobby_data(iface)?;
        let key = format!("{key_name}\0");
        let got = unsafe { read(iface, lobby, key.as_ptr()) };
        // A foreign pointer, read fault-safely: an `is_null` guard once let `0x011000010e05acda`
        // into `strlen` on the argument side of this file.
        let value =
            unsafe { er_game_base::mem::safe_read_cstr(got as usize, MAX_LOBBY_VALUE_LEN) }?;
        String::from_utf8(value).ok()
    }

    /// Is this the lobby an invader's query can actually see? Seamless filters on the
    /// advertisement marker pair, so a lobby without it is invisible. Reading the key changes
    /// nothing for anyone.
    fn is_advertisement_lobby(iface: usize, lobby: u64) -> bool {
        let Some(read) = get_lobby_data(iface) else {
            return false;
        };
        // The key the marker was written under, not the 1.9.9 constant.
        let observed = ADVERTISEMENT_KEY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(mut key_owned) = observed else {
            return false;
        };
        key_owned.push(0);
        let got = unsafe { read(iface, lobby, key_owned.as_ptr()) };
        // Same foreign-pointer rule as `published_value` above: fault-safe read, not a null check.
        let value = unsafe { er_game_base::mem::safe_read_cstr(got as usize, MAX_LOBBY_VALUE_LEN) };
        value.as_deref() == Some(ADVERTISEMENT_MARKER_VALUE.as_bytes())
    }

    fn get_lobby_data(iface: usize) -> Option<GetLobbyDataFn> {
        let vtable = unsafe { er_game_base::mem::safe_read_usize(iface) }?;
        let slot = unsafe {
            er_game_base::mem::safe_read_usize(vtable + GET_LOBBY_DATA_SLOT * size_of::<usize>())
        }?;
        (slot != 0).then(|| unsafe { core::mem::transmute::<usize, GetLobbyDataFn>(slot) })
    }

    /// Publish this host's map and effects if either changed. Safe to call every tick; failure
    /// paths are silent no-ops apart from the one-time lines below.
    pub fn publish_current_map() {
        // Both keys are decided before the early return: an unchanged map must not hold back an
        // effects change (a Dried Fingers use while standing still).
        let pending_map = pending_publish(current_block(), last_published().as_deref());
        let effects_value = pending_effects();
        if pending_map.is_none() && effects_value.is_none() {
            return;
        }
        // Names the block in the "no advertisement" line below.
        let value = match (pending_map.clone(), current_block()) {
            (Some(pending), _) => pending,
            (None, Some(block)) => map_value(block),
            (None, None) => "an unreadable block".to_owned(),
        };
        let Some(iface) = matchmaking() else {
            REFUSALS.fetch_add(1, Ordering::SeqCst);
            return;
        };
        // Observed, not derived (see `ADVERTISEMENT_LOBBY`). `None` is ordinary until the world is
        // opened.
        let Some(lobby) = advertisement_lobby() else {
            // Said once, so it is distinguishable from not hosting.
            if NO_ADVERTISEMENT_SAID.swap(true, Ordering::SeqCst) {
                return;
            }
            crate::standalone_log(format_args!(
                "lobby-publish: not advertising {value} -- Seamless has not declared an \
                 advertisement lobby where this module watches for one. Before the world is open \
                 that is the ordinary state; with the world open and other players able to join, \
                 it means no invader filtering on location can see this host, and the observer on \
                 SetLobbyData never caught the creation this session."
            ));
            return;
        };
        // Refuse rather than write somewhere nobody queries.
        if !is_advertisement_lobby(iface, lobby) {
            if REFUSALS.fetch_add(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "lobby-publish: REFUSED -- lobby {lobby:#x} does not carry Seamless's own \
                     advertisement marker, so an invader's query could never see it. Publishing \
                     there would look like success and match nobody."
                ));
            }
            return;
        }
        // Ownership, before anything is written: only the owner's lobby data survives the server.
        if we_own(iface, lobby) != Some(true) {
            if REFUSALS.fetch_add(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "lobby-publish: REFUSED -- lobby {lobby:#x} is not ours (owner \
                     {:#x}, we are {:#x}). Only a lobby's owner can publish to it; writing here \
                     would return success and be discarded by the server. This is the ordinary \
                     state while SEARCHING -- that field holds the host's lobby, not ours.",
                    lobby_owner(iface, lobby).unwrap_or(0),
                    local_steam_id().unwrap_or(0),
                ));
            }
            return;
        }
        // Two independent writes past one set of lobby checks.
        if let Some(value) = pending_map
            && write_one_key(iface, lobby, LOBBY_MAP_KEY, &value)
        {
            *LAST_PUBLISHED.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
        }
        if let Some(value) = effects_value
            && write_one_key(iface, lobby, LOBBY_HOST_EFFECTS_KEY, &value)
        {
            *LAST_EFFECTS.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
        }
    }

    /// The effects value to publish, or `None` when it is what the lobby already carries. Asked
    /// every tick: the rule toggles the instant the item is used, with no other event to hang on.
    fn pending_effects() -> Option<String> {
        // `None` is "session unreadable", which must not overwrite the key with `none`.
        let value = crate::host_effects::active_effects_value()?;
        let last = LAST_EFFECTS.lock().unwrap_or_else(|e| e.into_inner());
        (last.as_deref() != Some(value.as_str())).then_some(value)
    }

    /// Write one key, read it back, and count the result. `true` when the lobby now holds `value`
    /// (the return value of `SetLobbyData` proves nothing; see [`published_value`]).
    fn write_one_key(iface: usize, lobby: u64, key_name: &str, value: &str) -> bool {
        let Some(write) = set_lobby_data(iface) else {
            REFUSALS.fetch_add(1, Ordering::SeqCst);
            return false;
        };
        let key = format!("{key_name}\0");
        let payload = format!("{value}\0");
        // Our write goes through the observed slot, so silence the observer for its duration.
        IN_OUR_OWN_WRITE.store(true, Ordering::SeqCst);
        let ok = unsafe { write(iface, lobby, key.as_ptr(), payload.as_ptr()) };
        IN_OUR_OWN_WRITE.store(false, Ordering::SeqCst);
        if !ok {
            REFUSALS.fetch_add(1, Ordering::SeqCst);
            return false;
        }
        match published_value(iface, lobby, key_name) {
            Some(ref got) if got == value => {
                let n = PUBLISHES.fetch_add(1, Ordering::SeqCst) + 1;
                crate::standalone_log(format_args!(
                    "lobby-publish: {key_name} = {value} on lobby {lobby:#x} (#{n}, read back)"
                ));
                true
            }
            other => {
                REFUSALS.fetch_add(1, Ordering::SeqCst);
                crate::standalone_log(format_args!(
                    "lobby-publish: REFUSED -- wrote {key_name} = {value} to lobby \
                     {lobby:#x} and Steam accepted it, but reading it back gives {other:?}. The \
                     write did not stick; this host is NOT findable by location."
                ));
                false
            }
        }
    }

    /// The effects value last written, so an unchanged answer costs no Steam call.
    static LAST_EFFECTS: Mutex<Option<String>> = Mutex::new(None);

    fn last_published() -> Option<String> {
        LAST_PUBLISHED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    // ---------------------------------------------------------------------------------------
    // Which lobby is the advertisement: observed, not derived
    // ---------------------------------------------------------------------------------------

    /// The lobby id Seamless last wrote its own advertisement marker to. Seamless declares the
    /// advertisement by that write; the session field (`SESSION_LOBBY_ID_OFFSET`) lags on the
    /// previous lobby, and the owner, marker and read-back checks all pass on that wrong one.
    static ADVERTISEMENT_LOBBY: AtomicU64 = AtomicU64::new(0);
    /// The key the marker arrived under (hashed per build on 2.0.x), so the read-back asks for it.
    static ADVERTISEMENT_KEY: Mutex<Option<Vec<u8>>> = Mutex::new(None);
    /// Suppresses our own `SetLobbyData` calls in the observer, so publishing our key can never be
    /// mistaken for Seamless declaring an advertisement.
    static IN_OUR_OWN_WRITE: AtomicBool = AtomicBool::new(false);
    static ORIG_SET_LOBBY_DATA: AtomicUsize = AtomicUsize::new(0);
    static ORIG_ADD_STRING_FILTER: AtomicUsize = AtomicUsize::new(0);
    /// What Seamless computed before any substitution, so the toggle can be undone. Seamless never
    /// republishes it, so this is the only copy.
    static VANILLA_LOBBY_KEY: Mutex<Option<String>> = Mutex::new(None);
    /// Which pool the advertised lobby is in; `reapply_pool_if_toggled` closes a difference from
    /// the config.
    static POOL_APPLIED: AtomicBool = AtomicBool::new(false);
    static FILTER_HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);
    /// Set once the pool swap has been reported.
    static POOL_ANNOUNCED: AtomicBool = AtomicBool::new(false);
    static SET_HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);
    /// One decline explanation per process; the retry itself is every tick.
    static MATCHMAKING_DECLINE_LOGGED: AtomicBool = AtomicBool::new(false);
    static SET_HOOK_LIVE: AtomicUsize = AtomicUsize::new(0);

    /// How many of Seamless's own lobby writes to print before going quiet (a creation burst
    /// measured seven).
    const OBSERVED_WRITE_BUDGET: usize = 12;
    /// How many have been printed.
    static OBSERVED_WRITES: AtomicUsize = AtomicUsize::new(0);
    /// Seamless's `<level band>_<weapon band>` key name, learned from its own calls because 2.0.x
    /// hashes key names per build (2.0.1's band `21c40388...` and availability `91489e05...` appear
    /// nowhere on a 2.0.2 lobby; run `br-20261027-160220-2e56` saw the marker under `ca596760...`
    /// where 2.0.1 used `700f7f50...`).
    static SEAMLESS_BAND_KEY: Mutex<Option<String>> = Mutex::new(None);
    /// Seamless's advertised-availability key name, learned the same way: the key whose value is
    /// `true` or `false`.
    static SEAMLESS_AVAILABLE_KEY: Mutex<Option<String>> = Mutex::new(None);

    /// Render bytes Seamless wrote, exactly as they are.
    fn show(bytes: Option<&[u8]>) -> String {
        let Some(bytes) = bytes else {
            return "<unreadable>".to_owned();
        };
        // A write that is not valid UTF-8 is itself the finding.
        // UTF-8 Lossy: shown as written, never rejected.
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Print the key and value Seamless just wrote, for as long as the budget lasts. The installed
    /// `ersc.dll` holds neither `lobby_type` nor `yknx3_seamless_master_lobby` as plain strings, so
    /// only this hook shows what Seamless writes.
    fn report_observed_write(lobby: u64, key: Option<&[u8]>, value: usize) {
        if OBSERVED_WRITES.fetch_add(1, Ordering::SeqCst) >= OBSERVED_WRITE_BUDGET {
            return;
        }
        let value_bytes = unsafe { er_game_base::mem::safe_read_cstr(value, MAX_LOBBY_VALUE_LEN) };
        let shown_key = show(key);
        let shown_value = show(value_bytes.as_deref());
        crate::standalone_log(format_args!(
            "lobby-publish: observed Seamless write lobby={lobby:#x} key={shown_key:?} \
             value={shown_value:?}"
        ));
    }

    /// Learn Seamless's band and availability key names from one of its own `SetLobbyData` or
    /// `AddRequestLobbyListStringFilter` calls, by the shape of the value.
    ///
    /// A band value is `<digits>_<digits>` (`band_ladder::looks_like_band`) and availability is
    /// `true` or `false`; no other key seen on 2.0.1 or 2.0.2 carries either shape. Our own keys are
    /// refused by name. A later call naming a different key replaces the earlier one.
    fn learn_seamless_key(key: usize, value: usize, via: &str) {
        let Some(key_bytes) =
            (unsafe { er_game_base::mem::safe_read_cstr(key, MAX_LOBBY_KEY_LEN) })
        else {
            return;
        };
        let Some(value_bytes) =
            (unsafe { er_game_base::mem::safe_read_cstr(value, MAX_LOBBY_VALUE_LEN) })
        else {
            return;
        };
        let (Ok(key), Ok(value)) = (
            std::str::from_utf8(&key_bytes),
            std::str::from_utf8(&value_bytes),
        ) else {
            return;
        };
        if key.starts_with("er_invasion_warp") || key == LOBBY_KEY_NAME {
            return;
        }
        let (slot, what) = if er_invasion_warp_core::band_ladder::looks_like_band(value) {
            (&SEAMLESS_BAND_KEY, "band")
        } else if value == "true" || value == "false" {
            (&SEAMLESS_AVAILABLE_KEY, "availability")
        } else {
            return;
        };
        let mut learned = slot.lock().unwrap_or_else(|e| e.into_inner());
        if learned.as_deref() == Some(key) {
            return;
        }
        let previous = learned.replace(key.to_owned());
        drop(learned);
        crate::standalone_log(format_args!(
            "lobby-keys: Seamless names its {what} key {key} (value {value:?}, via {via}){}",
            previous.map_or(String::new(), |old| format!(", replacing {old}"))
        ));
    }

    /// Seamless's band key name for this ersc.dll, once one of its calls has shown it.
    #[must_use]
    pub fn seamless_band_key() -> Option<String> {
        SEAMLESS_BAND_KEY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Seamless's availability key name for this ersc.dll, once one of its calls has shown it.
    #[must_use]
    pub fn seamless_available_key() -> Option<String> {
        SEAMLESS_AVAILABLE_KEY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Watch Seamless declare its advertisement lobby. Observation only: every call is passed
    /// straight through, nothing is altered, and our own writes are ignored.
    unsafe extern "system" fn set_lobby_data_hook(
        iface: usize,
        lobby: usize,
        key: usize,
        value: usize,
    ) -> usize {
        // A frame ERSC entered: the scope makes `ersc_action` decline while it lives.
        let _ersc = crate::local_invasion_filter::lock_report::enter_ersc_callback();
        // Seamless's pointers, read through `safe_read_cstr` (the same pair from the same caller
        // crashed `CStr::from_ptr` in `pooled_key_for`).
        if !IN_OUR_OWN_WRITE.load(Ordering::SeqCst) {
            let key_bytes = unsafe { er_game_base::mem::safe_read_cstr(key, MAX_LOBBY_KEY_LEN) };
            report_observed_write(lobby as u64, key_bytes.as_deref(), value);
            learn_seamless_key(key, value, "SetLobbyData");
            // Matched on the value alone: on 2.0.x the marker arrives as
            //   key="700f7f504eb977a3c7899037923afe28083a7361b5fde7b098a76d8666bb0376"
            //   value="yknx3_seamless_master_lobby"
            // (captured live from this hook).
            {
                let value_bytes =
                    unsafe { er_game_base::mem::safe_read_cstr(value, MAX_LOBBY_VALUE_LEN) };
                if value_bytes.as_deref() == Some(ADVERTISEMENT_MARKER_VALUE.as_bytes()) {
                    let lobby = lobby as u64;
                    if let Some(bytes) = key_bytes.as_deref() {
                        *ADVERTISEMENT_KEY.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(bytes.to_vec());
                    }
                    let previous = ADVERTISEMENT_LOBBY.swap(lobby, Ordering::SeqCst);
                    if previous != lobby {
                        // Force a republish onto the new lobby.
                        *LAST_PUBLISHED.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        crate::standalone_log(format_args!(
                            "lobby-publish: Seamless declared its advertisement lobby {lobby:#x} \
                             (was {previous:#x}); republishing there"
                        ));
                    }
                }
            }
        }
        // The publish half of the opt-in pool; `add_string_filter_hook` is the search half, and
        // both go through `pooled_key`.
        let substituted = pooled_key_for(key, value);
        let value = substituted.as_ref().map_or(value, |s| s.as_ptr() as usize);

        let orig = ORIG_SET_LOBBY_DATA.load(Ordering::SeqCst);
        if orig == 0 {
            return 0;
        }
        unsafe { core::mem::transmute::<usize, er_hook::UnionFn>(orig)(iface, lobby, key, value) }
    }

    /// How far above the player's own matchmaking band the search is currently asking: two `u32`
    /// halves in one atomic, so Seamless's thread and the game task never see a torn pair.
    static BAND_RUNG: AtomicUsize = AtomicUsize::new(0);

    /// The rung the ladder is on.
    #[must_use]
    pub fn band_rung() -> er_invasion_warp_core::band_ladder::Rung {
        let packed = BAND_RUNG.load(Ordering::SeqCst);
        er_invasion_warp_core::band_ladder::Rung {
            level_steps: u32::try_from(packed >> 32).unwrap_or(0),
            weapon_steps: u32::try_from(packed & 0xFFFF_FFFF).unwrap_or(0),
        }
    }

    fn store_band_rung(rung: er_invasion_warp_core::band_ladder::Rung) {
        let packed = (rung.level_steps as usize) << 32 | (rung.weapon_steps as usize);
        BAND_RUNG.store(packed, Ordering::SeqCst);
    }

    /// Climb one rung. The ladder wraps; the second element is true on the lap boundary.
    pub fn climb_band() -> (er_invasion_warp_core::band_ladder::Rung, bool) {
        let (next, restarted) = band_rung().next_or_restart();
        store_band_rung(next);
        (next, restarted)
    }

    /// Return to the player's own band, for a search that has been stood down.
    pub fn reset_band() {
        store_band_rung(er_invasion_warp_core::band_ladder::Rung::own());
    }

    /// Seamless's band value for this filter call, rewritten for the current search. Our own two
    /// keys are refused by name.
    fn band_ladder_value(key: usize, value: usize) -> Option<std::ffi::CString> {
        // Only a search this mod's own finger started is rewritten; the Challenger's Lynchpin
        // reaches this function too and keeps its normal bracket by design.
        if !crate::invade_difficulty::applies_to_this_search() {
            return None;
        }
        let rung = band_rung();
        // A host the sweep located publishes its own band, which outranks the ladder (run
        // `br-20260918-231013-c51f`: every field matched the friend's lobby except the band, sent
        // as `0_0` against his `2_1`).
        let targeted = crate::lobby_preflight::found_host_band();
        // A pick binds to the whole finger search, near half included.
        let picked = !crate::invade_difficulty::current().is_own();
        if rung.is_own() && targeted.is_none() && !picked {
            return None;
        }
        let key_bytes = unsafe { er_game_base::mem::safe_read_cstr(key, MAX_LOBBY_KEY_LEN) }?;
        if key_bytes == LOBBY_MAP_KEY.as_bytes() || key_bytes == LOBBY_HOST_EFFECTS_KEY.as_bytes() {
            return None;
        }
        let value_bytes = unsafe { er_game_base::mem::safe_read_cstr(value, MAX_LOBBY_VALUE_LEN) }?;
        let original = std::str::from_utf8(&value_bytes).ok()?;
        if !er_invasion_warp_core::band_ladder::looks_like_band(original) {
            return None;
        }
        // The player's explicit pick first, then the located host, then the ladder.
        if let Some(band) = crate::invade_difficulty::band_for(original) {
            if !BAND_CLIMB_SAID.swap(true, Ordering::SeqCst) {
                crate::standalone_log(format_args!(
                    "invade-bracket: asking for {band} instead of {original} -- aimed at {}. \
                     Seamless matches this value for equality, so this is the whole of what the \
                     setting does: only hosts in that bracket can answer any query this search \
                     sends, near half included. Printed once per change.",
                    crate::invade_difficulty::current().describe()
                ));
            }
            crate::invade_below_penalty::observe_band(&band, original);
            return std::ffi::CString::new(band).ok();
        }
        if let Some(band) = targeted {
            if band == original {
                return None;
            }
            // Never aim below the player's own band on either axis, as `band_ladder::climbed` and
            // `BracketChoice::band_for` also refuse.
            if let (Some((want_level, want_weapon)), Some((own_level, own_weapon))) = (
                er_invasion_warp_core::band_ladder::split_band(&band),
                er_invasion_warp_core::band_ladder::split_band(original),
            ) && (want_level < own_level || want_weapon < own_weapon)
            {
                if !BAND_CLIMB_SAID.swap(true, Ordering::SeqCst) {
                    crate::standalone_log(format_args!(
                        "band-ladder: the host this search located publishes {band}, which is below \
                         this character's own {original} on at least one axis, so the query is left \
                         as Seamless built it. Aiming down would put this player on somebody weaker \
                         who never agreed to it. Printed once per rung."
                    ));
                }
                return None;
            }
            if !BAND_CLIMB_SAID.swap(true, Ordering::SeqCst) {
                crate::standalone_log(format_args!(
                    "band-ladder: asking for {band} instead of {original} -- not a rung, but the \
                     band the host this search is pointed at publishes on their own lobby. The \
                     ladder walks bands nobody has been seen in; a located host's band is read, \
                     not guessed. Printed once per rung."
                ));
            }
            crate::invade_below_penalty::observe_band(&band, original);
            return std::ffi::CString::new(band).ok();
        }
        let climbed = er_invasion_warp_core::band_ladder::climbed(original, rung)?;
        if !BAND_CLIMB_SAID.swap(true, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "band-ladder: asking for {climbed} instead of {original} -- the nearby ring at \
                 this player's own band answered nothing, so the search is climbing. Seamless \
                 matches this value for equality, so a host one band away cannot be returned by \
                 any query at all; measured 2026-09-17, six searches at `2_1` found nobody and \
                 the first at `2_2` found the host. Printed once per rung."
            ));
        }
        crate::invade_below_penalty::observe_band(&climbed, original);
        std::ffi::CString::new(climbed).ok()
    }

    /// One line per rung rather than one per query, which is five a search.
    static BAND_CLIMB_SAID: AtomicBool = AtomicBool::new(false);

    /// Let the next rung announce itself.
    pub fn allow_band_climb_notice() {
        BAND_CLIMB_SAID.store(false, Ordering::SeqCst);
    }

    /// Seamless's own key for the value that decides which pool a lobby belongs to.
    pub const LOBBY_KEY_NAME: &str = "lobby_key";

    /// Steam's own ceiling on a lobby-data key (`k_nMaxLobbyKeyLength`), the read bound for
    /// foreign key pointers.
    const MAX_LOBBY_KEY_LEN: usize = 255;

    /// Steam's ceiling on a lobby-data value (`k_cubChatMetadataMax`); the real `lobby_key` value
    /// is 16 characters.
    const MAX_LOBBY_VALUE_LEN: usize = 8192;

    /// If this call carries Seamless's `lobby_key` and the user opted into the DLL pool, the
    /// replacement to pass instead. The caller must keep the buffer alive across the call; Steam
    /// copies it during the call.
    fn pooled_key_for(key: usize, value: usize) -> Option<std::ffi::CString> {
        // Seamless/Steam pointers: garbage non-null `key`s (`0x011000010e05acda`,
        // `0x0110000107be5e2c`) crashed the game in `strlen` here on 2026-08-23 (bd
        // `ersc-steam-garbage-key-ptr-crashes-lobby-publish-2026-08-24`). `safe_read_cstr` reads
        // through `ReadProcessMemory`, fails closed, bounds the terminator and rejects null.
        let key_bytes = unsafe { er_game_base::mem::safe_read_cstr(key, MAX_LOBBY_KEY_LEN) }?;
        if key_bytes != LOBBY_KEY_NAME.as_bytes() {
            return None;
        }
        let value_bytes = unsafe { er_game_base::mem::safe_read_cstr(value, MAX_LOBBY_VALUE_LEN) }?;
        let original = std::str::from_utf8(&value_bytes).ok()?;
        // Remember what Seamless computed, for `reapply_pool_if_toggled`.
        if !original.is_empty() {
            let mut remembered = VANILLA_LOBBY_KEY.lock().unwrap_or_else(|e| e.into_inner());
            if remembered.as_deref() != Some(original) {
                *remembered = Some(original.to_owned());
            }
        }
        let config = crate::local_invasion_filter::current_config_snapshot()?;
        let pooled =
            er_invasion_warp_core::lobby_pool::pooled_lobby_key(config.dll_users_only, original)?;
        if !POOL_ANNOUNCED.swap(true, Ordering::SeqCst) {
            crate::standalone_log(format_args!(
                "lobby-pool: dll_users_only is ON -- Seamless's match key {} becomes {}. You will \
                 only meet players running this DLL with the same option, for hosting AND \
                 invading; the vanilla population is invisible in both directions.",
                &original[..original.len().min(12)],
                &pooled[..pooled.len().min(12)],
            ));
        }
        std::ffi::CString::new(pooled).ok()
    }

    /// Seamless's own `lobby_key` for this session, pool substitution applied, learned without
    /// touching `ersc.dll` (detouring its builder at `ersc+0xad6e0` crashed the game; see the note
    /// at the lobby-key observer install). Two sources, in order:
    ///
    /// 1. [`VANILLA_LOBBY_KEY`], recorded by [`pooled_key_for`] from `SetLobbyData` (host) or
    ///    `AddRequestLobbyListStringFilter` (every Seamless query, so invaders have it too); the
    ///    transform is applied here.
    /// 2. The value on the advertisement lobby, read back from Steam (already transformed), for a
    ///    lobby created before the observers were installed.
    ///
    /// `add_string_filter_hook` leaves our own queries alone for that reason; see
    /// [`own_query_in_flight`].
    #[must_use]
    pub fn seamless_match_key() -> Option<String> {
        let recorded = VANILLA_LOBBY_KEY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(vanilla) = recorded {
            return Some(key_for_our_own_query(&vanilla));
        }
        let iface = matchmaking()?;
        let lobby = advertisement_lobby()?;
        let published = published_value(iface, lobby, LOBBY_KEY_NAME)?;
        // An absent key reads back as the empty string, a pool nobody is in.
        (!published.is_empty()).then_some(published)
    }

    /// Put Seamless's untouched key into this player's pool, exactly as [`pooled_key_for`] does.
    fn key_for_our_own_query(vanilla: &str) -> String {
        crate::local_invasion_filter::current_config_snapshot()
            .and_then(|config| {
                er_invasion_warp_core::lobby_pool::pooled_lobby_key(config.dll_users_only, vanilla)
            })
            .unwrap_or_else(|| vanilla.to_owned())
    }

    /// Move an existing advertisement into or out of the DLL pool when the option is toggled. The
    /// search half follows the config live, but Seamless writes its advertisement only at
    /// `CreateLobby`, so without this a toggle while hosting searches in one pool and advertises in
    /// the other. Safe to call every tick.
    pub fn reapply_pool_if_toggled() {
        let Some(config) = crate::local_invasion_filter::current_config_snapshot() else {
            return;
        };
        let wanted = config.dll_users_only;
        // Nothing to convert to or from until Seamless has published at least once.
        let vanilla = {
            let guard = VANILLA_LOBBY_KEY.lock().unwrap_or_else(|e| e.into_inner());
            guard.clone()
        };
        let Some(vanilla) = vanilla else {
            return;
        };
        if POOL_APPLIED.load(Ordering::SeqCst) == wanted {
            return;
        }
        let Some(iface) = matchmaking() else {
            return;
        };
        let Some(lobby) = advertisement_lobby() else {
            return;
        };
        if we_own(iface, lobby) != Some(true) {
            return;
        }
        let Some(write) = set_lobby_data(iface) else {
            return;
        };
        let value = if wanted {
            match er_invasion_warp_core::lobby_pool::pooled_lobby_key(true, &vanilla) {
                Some(pooled) => pooled,
                None => return,
            }
        } else {
            vanilla.clone()
        };
        let key = format!("{LOBBY_KEY_NAME}\0");
        let payload = format!("{value}\0");
        // Suppress the substituting hook so the value is not transformed twice.
        IN_OUR_OWN_WRITE.store(true, Ordering::SeqCst);
        let ok = unsafe { write(iface, lobby, key.as_ptr(), payload.as_ptr()) };
        IN_OUR_OWN_WRITE.store(false, Ordering::SeqCst);
        if !ok {
            return;
        }
        POOL_APPLIED.store(wanted, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "lobby-pool: dll_users_only turned {} -- re-advertised lobby {lobby:#x} under the {} \
             match key, so the search and the advertisement are in the same pool",
            if wanted { "ON" } else { "OFF" },
            if wanted { "DLL-pool" } else { "vanilla" },
        ));
    }

    /// `ISteamMatchmaking::AddRequestLobbyListStringFilter` — the search half of the pool swap.
    ///
    /// Seamless filters on `lobby_key` here with `k_ELobbyComparisonEqual`, so a substitution makes
    /// the outgoing query ask for our pool instead of the vanilla one.
    unsafe extern "system" fn add_string_filter_hook(
        iface: usize,
        key: usize,
        value: usize,
        comparison: usize,
    ) -> usize {
        // A frame ERSC entered: the scope makes `ersc_action` decline while it lives.
        let _ersc = crate::local_invasion_filter::lock_report::enter_ersc_callback();
        // Before either rewrite, so the name is learned from Seamless's own value.
        if !own_query_in_flight() {
            learn_seamless_key(key, value, "search filter");
        }
        // Our own queries already carry the transformed key; transforming twice is a pool of one.
        let substituted = (!own_query_in_flight())
            .then(|| pooled_key_for(key, value))
            .flatten();
        let value = substituted.as_ref().map_or(value, |s| s.as_ptr() as usize);
        // The band ladder: Seamless matches `<level band>_<weapon band>` for equality, so a host
        // one band away answers nothing until the climb reaches Steam here.
        let climbed = (!own_query_in_flight())
            .then(|| band_ladder_value(key, value))
            .flatten();
        let value = climbed.as_ref().map_or(value, |s| s.as_ptr() as usize);
        let orig = ORIG_ADD_STRING_FILTER.load(Ordering::SeqCst);
        if orig == 0 {
            return 0;
        }
        unsafe {
            core::mem::transmute::<usize, er_hook::UnionFn>(orig)(iface, key, value, comparison)
        }
    }

    /// Install the search-side substitution. Idempotent; retries until Steam is resolvable.
    pub fn install_pool_filter_hook() -> usize {
        if FILTER_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
            return 0;
        }
        let Some(iface) = matchmaking() else {
            FILTER_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        let Some(vtable) = (unsafe { er_game_base::mem::safe_read_usize(iface) }) else {
            FILTER_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        let Some(address) = (unsafe {
            er_game_base::mem::safe_read_usize(vtable + ADD_STRING_FILTER_SLOT * size_of::<usize>())
        }) else {
            FILTER_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        if address == 0 {
            FILTER_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        }
        match unsafe {
            er_hook::register_union_hook(
                address,
                add_string_filter_hook as er_hook::UnionFn,
                &ORIG_ADD_STRING_FILTER,
            )
        } {
            Ok(()) => {
                crate::standalone_log(format_args!(
                    "lobby-pool: hooked AddRequestLobbyListStringFilter at {address:#x}"
                ));
                1
            }
            Err(status) => {
                crate::standalone_log(format_args!(
                    "lobby-pool: could not hook AddRequestLobbyListStringFilter: {status:?}"
                ));
                0
            }
        }
    }

    /// Install the advertisement observer. Idempotent; retries until Steam is resolvable.
    pub fn install_advertisement_observer() -> usize {
        if SET_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
            return 0;
        }
        let Some(iface) = matchmaking() else {
            // Said once, so a retrying install is distinguishable from `steam_hooks = false`.
            if !MATCHMAKING_DECLINE_LOGGED.swap(true, Ordering::SeqCst) {
                crate::standalone_log(format_args!(
                    "lobby-publish: the three Steam detours are NOT installed -- \
                     ISteamMatchmaking is not resolvable yet (steam_api64.dll absent, or its \
                     accessor has not returned an interface). This is a retry, not a refusal: it \
                     is attempted again every tick. `steam_hooks` is ON; if it were OFF this line \
                     would not appear at all, which is how to tell the two apart."
                ));
            }
            SET_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        let Some(vtable) = (unsafe { er_game_base::mem::safe_read_usize(iface) }) else {
            SET_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        let Some(address) = (unsafe {
            er_game_base::mem::safe_read_usize(vtable + SET_LOBBY_DATA_SLOT * size_of::<usize>())
        }) else {
            SET_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        match unsafe {
            er_hook::register_union_hook(
                address,
                set_lobby_data_hook as er_hook::UnionFn,
                &ORIG_SET_LOBBY_DATA,
            )
        } {
            Ok(()) => {
                SET_HOOK_LIVE.store(1, Ordering::SeqCst);
                1
            }
            Err(status) => {
                crate::standalone_log(format_args!(
                    "lobby-publish: could not observe SetLobbyData: {status:?} -- the advertisement \
                     lobby cannot be identified, so publishing will REFUSE rather than guess"
                ));
                0
            }
        }
    }

    /// The advertisement lobby, or `None` if Seamless has not declared one this session. Never a
    /// fallback to the session field.
    #[must_use]
    pub fn advertisement_lobby() -> Option<u64> {
        let lobby = ADVERTISEMENT_LOBBY.load(Ordering::SeqCst);
        (lobby != 0).then_some(lobby)
    }

    /// Trampoline to Steam's own `RequestLobbyList`.
    static ORIG_REQUEST_LOBBY_LIST: AtomicUsize = AtomicUsize::new(0);
    /// An install has been attempted. Cleared on transient failures so the next tick retries;
    /// left set when the hook itself was refused.
    static HUNT_HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);
    /// The detour is live, for the oracle (a failed install must not read as hooked).
    static HUNT_HOOK_LIVE: AtomicUsize = AtomicUsize::new(0);
    static FILTERS_ADDED: AtomicUsize = AtomicUsize::new(0);
    /// So a refusal is explained once rather than every query.
    static HUNT_REFUSAL_SAID: AtomicUsize = AtomicUsize::new(0);

    type AddStringFilterFn = unsafe extern "system" fn(usize, *const u8, *const u8, i32);

    /// `k_ELobbyComparisonEqual`, the comparison Seamless uses for every string filter.
    const LOBBY_COMPARISON_EQUAL: i32 = 0;

    /// Add our location filter to the query Seamless is about to send, before the original
    /// consumes the accumulated filters. Narrows only our own results; hosts without this DLL drop
    /// out, which is why hunt is opt-in.
    ///
    /// `RequestLobbyList(this)` takes only `this`; the extra three of the union's four-argument
    /// shape are registers the callee never reads under Win64 fastcall.
    unsafe extern "system" fn request_lobby_list_hook(
        iface: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> usize {
        // The detour is at the method's entry, so it also catches `lobby_preflight`'s own queries
        // through the flat export; those carry their own filters and are not an ERSC frame.
        if own_query_in_flight() {
            let orig = ORIG_REQUEST_LOBBY_LIST.load(Ordering::SeqCst);
            if orig == 0 {
                return 0;
            }
            return unsafe {
                core::mem::transmute::<usize, er_hook::UnionFn>(orig)(iface, b, c, d)
            };
        }
        // A frame ERSC entered: the scope makes `ersc_action` decline while it lives.
        let _ersc = crate::local_invasion_filter::lock_report::enter_ersc_callback();
        // Filters accumulate on the interface singleton and the next request consumes all of them,
        // so staging and request are held together against our own queries.
        let _staging = lock_query_staging();
        // Said on the first call, so a live detour that never runs is distinguishable from one
        // whose `hunt_target` declines.
        let hits = REQUESTS_SEEN.fetch_add(1, Ordering::SeqCst) + 1;
        if hits == 1 {
            crate::standalone_log(format_args!(
                "hunt: RequestLobbyList reached our detour for the first time -- so Seamless does                  ask Steam through this slot, and anything the ladder decides can reach the query."
            ));
        }
        if let Some(value) = hunt_target()
            && let Some(add) = add_string_filter(iface)
        {
            let key = format!("{LOBBY_MAP_KEY}\0");
            let payload = format!("{value}\0");
            unsafe {
                add(
                    iface,
                    key.as_ptr(),
                    payload.as_ptr(),
                    LOBBY_COMPARISON_EQUAL,
                )
            };
            let n = FILTERS_ADDED.fetch_add(1, Ordering::SeqCst) + 1;
            // On change, not once (see `HUNT_DECISION_SAID`); every tile asked for is named.
            {
                let reach = crate::local_invasion_filter::finger_reach();
                say_hunt_decision(&format!(
                    "hunt: filter=on reach={reach} target={value} (query #{n}) -- this query is \
                     narrowed to one place, so only hosts running this DLL can answer it. If the \
                     row now in force is `Both near and far`, this line is the bug rather than the \
                     report of it."
                ));
            }
            if n == 1 {
                // The flag as this call saw it: config load and this decision have disagreed
                // before (run br-20260916-083935-5990).
                let flag = crate::local_invasion_filter::current_config_snapshot().map_or(
                    "<no snapshot>",
                    |config| if config.hunt { "true" } else { "false" },
                );
                crate::standalone_log(format_args!(
                    "hunt: asking Steam for hosts at {value} only (#{n}), \
                     search_by_location={flag} at this call -- hosts without this DLL do not \
                     publish the key and will not be returned. If that flag reads false, this \
                     filter should not have gone out and the query was narrowed against the \
                     user's settings."
                ));
            }
        }
        let orig = ORIG_REQUEST_LOBBY_LIST.load(Ordering::SeqCst);
        if orig == 0 {
            return 0;
        }
        unsafe { core::mem::transmute::<usize, er_hook::UnionFn>(orig)(iface, b, c, d) }
    }

    /// Held from the first filter written onto the matchmaking interface until the request that
    /// consumes them.
    static QUERY_STAGING: Mutex<()> = Mutex::new(());

    thread_local! {
        /// Set while this thread is building and sending a query of this mod's own.
        static OWN_QUERY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn lock_query_staging() -> std::sync::MutexGuard<'static, ()> {
        match QUERY_STAGING.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Whether this thread is inside a query of our own.
    #[must_use]
    pub fn own_query_in_flight() -> bool {
        OWN_QUERY.with(std::cell::Cell::get)
    }

    /// Claim the matchmaking interface for a query of our own, for as long as the guard lives: the
    /// staging lock keeps Seamless's request from consuming our filters, and the thread flag keeps
    /// our detour from narrowing our request.
    #[must_use]
    pub fn stage_own_query() -> OwnQuery {
        let lock = lock_query_staging();
        OWN_QUERY.with(|flag| flag.set(true));
        OwnQuery { _lock: lock }
    }

    /// The guard [`stage_own_query`] hands back. Dropping it releases both halves.
    pub struct OwnQuery {
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for OwnQuery {
        fn drop(&mut self) {
            OWN_QUERY.with(|flag| flag.set(false));
        }
    }

    fn add_string_filter(iface: usize) -> Option<AddStringFilterFn> {
        let vtable = unsafe { er_game_base::mem::safe_read_usize(iface) }?;
        let slot = unsafe {
            er_game_base::mem::safe_read_usize(vtable + ADD_STRING_FILTER_SLOT * size_of::<usize>())
        }?;
        (slot != 0).then(|| unsafe { core::mem::transmute::<usize, AddStringFilterFn>(slot) })
    }

    /// The ring this search is walking, keyed by its anchor tile so a new tile restarts it.
    static SEARCH: Mutex<Option<(u32, er_invasion_warp_core::search_ring::SearchRing)>> =
        Mutex::new(None);

    /// Whether the "asking for everywhere" line has been said for the current ring; cleared
    /// whenever the ring yields a step.
    static EVERYWHERE_SAID: AtomicU8 = AtomicU8::new(0);

    /// How many times `RequestLobbyList` has reached our detour, filtered or not.
    static REQUESTS_SEEN: AtomicUsize = AtomicUsize::new(0);

    /// Whether the near-and-far unfiltered line has been said.
    static NEAR_AND_FAR_UNFILTERED_SAID: AtomicUsize = AtomicUsize::new(0);

    /// Whether the sweep's hit has been reported.
    static SWEEP_HIT_SAID: AtomicUsize = AtomicUsize::new(0);

    /// The last hunt decision written to the log, keyed on the rendered line, so a change (another
    /// row, another tile, a filter that should have come off) is one line and a repeat is none.
    static HUNT_DECISION_SAID: Mutex<Option<String>> = Mutex::new(None);

    /// Write a hunt decision to the log when it differs from the one before it.
    fn say_hunt_decision(line: &str) {
        let Ok(mut said) = HUNT_DECISION_SAID.lock() else {
            return;
        };
        if said.as_deref() == Some(line) {
            return;
        }
        *said = Some(line.to_owned());
        crate::standalone_log(format_args!("{line}"));
    }

    fn hunt_target() -> Option<String> {
        // The finger's reach alone decides whether this query is narrowed; `config.hunt` cannot,
        // because `apply_finger_override` writes it. `FINGER_REACH_NONE` means no finger started
        // this search, so it is left as Seamless built it. Narrowing on `er_invasion_warp_map`
        // keeps only hosts running this DLL: run `br-20260917-230843-fc3b`
        // (`scripts/er-lobby-search-proof.py`) measured
        //
        // ```text
        // unfiltered control                 matching=50
        // seamless shape                     matching=50
        // exists: any block id at all        matching=1
        // nearby m61_48_45_00 (+ block key)  matching=1     <- the only nonzero tile of nine
        // ```
        //
        // with all 21 advertisement lobbies on this player's own `lobby_key`
        // (`34154670c4dbf5367ce52ead9513b62d00bf1e719f2f87107ae061666896ef59`), so the pool was
        // not the cause. Each branch below names itself, since several end unfiltered for
        // different reasons.
        let reach = crate::local_invasion_filter::finger_reach();
        if reach == crate::local_invasion_filter::FINGER_REACH_NONE {
            say_hunt_decision(&format!(
                "hunt: decision=no_finger -- no invasion finger asked for this search, so the \
                 query goes out exactly as Seamless built it. Narrowing it would filter on \
                 `{LOBBY_MAP_KEY}`, a key only this DLL publishes: on run \
                 br-20260917-230843-fc3b that filter took a reachable population of 50 hosts down \
                 to 1, which is every host not running this mod removed from a search nobody \
                 pointed anywhere."
            ));
            return None;
        }
        let reach_is_near_and_far = crate::local_invasion_filter::finger_reach_is_near_and_far();
        // The neighbourhood sweep asked every nearby place directly, so its answer outranks the
        // ring's rotation, and it separates the two halves of `Both near and far`.
        match crate::lobby_preflight::nearby() {
            crate::lobby_preflight::Nearby::Found(block) => {
                let target = map_value(BlockKey::from_raw(block));
                say_hunt_decision(&format!(
                    "hunt: decision=sweep_hit reach={reach} target={target} -- a nearby place \
                     answered with a host in it, so this query asks for that one rather than \
                     continuing the rotation."
                ));
                return Some(target);
            }
            // The far half: every nearby place answered zero, so the filter comes off for good.
            // `Nearby only` never takes this branch.
            crate::lobby_preflight::Nearby::Empty(asked) if reach_is_near_and_far => {
                say_hunt_decision(&format!(
                    "hunt: decision=near_and_far_after_sweep -- all {asked} nearby place(s) \
                     answered zero, so the near half of `Both near and far` is over and this \
                     query goes out with no filter of ours at all."
                ));
                return None;
            }
            _ => {}
        }
        // Nobody anywhere publishes a block id (`lobby_preflight`'s single
        // `k_ELobbyComparisonNotEqual` query, with controls), so every ring step is provably empty
        // and the far half starts now. `Unknown` does not take this branch. `Both near and far`
        // only: `Nearby only` stays inside its radius by design, and its ring rewinds and goes
        // round again (`advance_ring`'s `None =>` arm) even though it is provably empty.
        if reach_is_near_and_far
            && crate::lobby_preflight::verdict() == crate::lobby_preflight::Verdict::NobodyPublishes
        {
            say_hunt_decision(&format!(
                "hunt: decision=nobody_publishes -- the pre-flight query found no host anywhere \
                 carrying `{LOBBY_MAP_KEY}`, so the ring would be empty at every step. This query \
                 goes out with Seamless's own shape and no location filter. `Both near and far` \
                 only: this is that row's far half arriving early, and the row that asked to stay \
                 near does not take it."
            ));
            return None;
        }
        let config = crate::local_invasion_filter::current_config_snapshot()?;
        let marked: Vec<u32> = config.allowed_blocks.iter().copied().collect();
        // Exclusions bind hunt as well as the reject filter.
        let excluded: Vec<u32> = config.blocked_blocks.iter().copied().collect();
        // `true`, not `config.hunt`: the finger already decided (see the top of this function).
        let finger_asked_to_narrow = true;
        if let Some(why) = hunt_refusal(finger_asked_to_narrow, &marked, &excluded, current_block())
        {
            if HUNT_REFUSAL_SAID.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!("{why}"));
            }
            return None;
        }
        let Some(centre) =
            hunt_filter_value(finger_asked_to_narrow, &marked, &excluded, current_block())
        else {
            // What the refusal above does not recognise.
            say_hunt_decision(
                "hunt: decision=no_centre -- hunt is on and nothing refused it, but no marked \
                 block and no readable current block gave a value, so the query goes out \
                 unfiltered by accident. `Nearby only` reaching this is a bug: that row is \
                 supposed to narrow.",
            );
            return None;
        };
        if config.prefilter_radius == 0 {
            return Some(centre);
        }
        let Some(here) = current_block() else {
            // No readable block means no ring to draw; the single-tile value still stands.
            return Some(centre);
        };
        match peek_ring(
            here,
            config.prefilter_radius,
            crate::local_invasion_filter::may_widen_to_anywhere(),
        ) {
            RingStep::Ask(value) => Some(value),
            // The last rung: no filter, the whole population answers.
            RingStep::Everywhere => None,
            // No ring: fall back to the single tile rather than widen.
            RingStep::Unavailable => Some(centre),
        }
    }

    /// What one round of the widening search should ask Steam for. An enum because "ask
    /// everywhere" and "no ring could be built" are opposites, and as two `None`s an `Option`
    /// combinator collapsed the first into the second (run br-20260915-173522-e76b).
    #[derive(Clone)]
    enum RingStep {
        /// Ask for this location.
        Ask(String),
        /// Add no filter at all -- the ring is spent and the player opted into everywhere.
        Everywhere,
        /// No ring could be built or read; the caller decides what to fall back to.
        Unavailable,
    }

    /// Take the next tile of the widening search, announcing each step. `Everywhere` only when the
    /// ring is spent and the player opted into it; otherwise a spent ring rewinds and keeps asking
    /// inside the radius.
    fn advance_ring(
        here: er_invasion_warp_core::invasion_warp::BlockKey,
        radius: u8,
        everywhere: bool,
    ) -> RingStep {
        /// One rung, taken while the ring's lock is held and acted on after it is dropped.
        enum Taken {
            Step(er_invasion_warp_core::search_ring::Step),
            Spent(usize),
            Stuck,
        }
        // The lock is scoped: the code below calls into the game (place names, banners), and
        // holding `SEARCH` there deadlocked against the menu thread restarting the ladder.
        let taken = {
            let Ok(mut guard) = SEARCH.lock() else {
                return RingStep::Unavailable;
            };
            let restart = guard
                .as_ref()
                .is_none_or(|(anchor, _)| *anchor != here.raw());
            if restart {
                // The same place list the recital and the sweep walk (grid arithmetic yields one
                // place in a legacy dungeon).
                *guard = Some((
                    here.raw(),
                    er_invasion_warp_core::search_ring::SearchRing::from_places(
                        crate::local_invasion_filter::search_banner::nearby_ring_blocks(
                            here.raw(),
                            radius,
                        ),
                    ),
                ));
            }
            let Some((_, ring)) = guard.as_mut() else {
                return RingStep::Unavailable;
            };
            match ring.advance() {
                Some(step) => Taken::Step(step),
                // `nearby` distinguishes a spent neighbourhood from a one-tile ring (a legacy
                // dungeon block id encodes dungeon and floor, not position).
                None if everywhere => Taken::Spent(ring.len().saturating_sub(1)),
                None => {
                    // Nearby-only: go round again, inside the radius and still announced.
                    ring.rewind();
                    match ring.advance() {
                        Some(step) => Taken::Step(step),
                        None => Taken::Stuck,
                    }
                }
            }
        };
        let step = match taken {
            Taken::Stuck => return RingStep::Ask(map_value(here)),
            Taken::Spent(nearby) => {
                if EVERYWHERE_SAID.swap(1, Ordering::SeqCst) == 0 {
                    crate::standalone_log(format_args!(
                        "prefilter: the ring is spent ({nearby} nearby location(s) tried) -- \
                         dropping the location filter and asking for everywhere. Every query \
                         round from here asks the same unfiltered question, so this is said once."
                    ));
                }
                let notice = crate::local_invasion_filter::current_config_snapshot()
                    .is_none_or(|config| config.reject_notice);
                // With `hunt` the widened query still keeps a key only this mod's hosts publish.
                let mod_only = crate::local_invasion_filter::current_config_snapshot()
                    .is_some_and(|config| config.hunt);
                crate::local_invasion_filter::banner::announce_search_everywhere(
                    notice, nearby, mod_only,
                );
                return RingStep::Everywhere;
            }
            Taken::Step(step) => step,
        };
        EVERYWHERE_SAID.store(0, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "prefilter: asking for {} ({} of {})",
            map_value(step.block),
            step.ordinal,
            step.total
        ));
        let notice = crate::local_invasion_filter::current_config_snapshot()
            .is_none_or(|config| config.reject_notice);
        crate::local_invasion_filter::banner::announce_prefilter_step(
            notice,
            step.block.raw(),
            step.ordinal,
            step.total,
        );
        RingStep::Ask(map_value(step.block))
    }

    /// Where the ladder points, with the tile it was anchored at. Queries read it (several per
    /// attempt); only `advance_search_place` moves it, once per failed attempt. `Everywhere` is
    /// stored because `SearchRing::exhausted` is already true when the last tile is handed out.
    static CURRENT_RUNG: Mutex<Option<(u32, RingStep)>> = Mutex::new(None);

    /// Take the next place and remember it, so later queries ask for it without moving on.
    fn take_next_place(
        here: er_invasion_warp_core::invasion_warp::BlockKey,
        radius: u8,
        everywhere: bool,
    ) -> RingStep {
        let step = advance_ring(here, radius, everywhere);
        if !matches!(step, RingStep::Unavailable)
            && let Ok(mut guard) = CURRENT_RUNG.lock()
        {
            *guard = Some((here.raw(), step.clone()));
        }
        step
    }

    /// Where this query round should ask, without moving the ladder on. Takes the first rung when
    /// nothing has been taken or the anchor tile changed (a new search).
    fn peek_ring(
        here: er_invasion_warp_core::invasion_warp::BlockKey,
        radius: u8,
        everywhere: bool,
    ) -> RingStep {
        if let Ok(guard) = CURRENT_RUNG.lock()
            && let Some((anchor, step)) = guard.as_ref()
            && *anchor == here.raw()
        {
            return step.clone();
        }
        take_next_place(here, radius, everywhere)
    }

    /// Move the search to the next place, because the attempt at this one found nobody: one
    /// attempt, one rung, one banner. Silent when there is no ladder (hunt off, no readable block,
    /// radius zero).
    pub fn advance_search_place() {
        let Some(config) = crate::local_invasion_filter::current_config_snapshot() else {
            return;
        };
        if !config.hunt || config.prefilter_radius == 0 {
            return;
        }
        let Some(here) = current_block() else {
            return;
        };
        take_next_place(
            here,
            config.prefilter_radius,
            crate::local_invasion_filter::may_widen_to_anywhere(),
        );
    }

    /// Begin the ladder again at the player's own tile, for a search that has just been armed.
    pub fn restart_search_ladder() {
        // A new search opens in its near half, with no penalty tripwire from the last one.
        crate::invade_difficulty::leave_far_half(
            "a finger armed a new search, which opens in its near half",
        );
        crate::invade_below_penalty::forget();
        if let Ok(mut guard) = CURRENT_RUNG.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = SEARCH.lock()
            && let Some((_, ring)) = guard.as_mut()
        {
            ring.rewind();
        }
        EVERYWHERE_SAID.store(0, Ordering::SeqCst);
        // A new search reports its own decisions.
        NEAR_AND_FAR_UNFILTERED_SAID.store(0, Ordering::SeqCst);
        SWEEP_HIT_SAID.store(0, Ordering::SeqCst);
    }

    /// Install the query-narrowing hook. Idempotent; only ever called when hunt is configured on.
    pub fn install_hunt_hook() -> usize {
        if HUNT_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
            return 0;
        }
        let Some(iface) = matchmaking() else {
            HUNT_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        let Some(vtable) = (unsafe { er_game_base::mem::safe_read_usize(iface) }) else {
            // Transient: retry next tick.
            HUNT_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        let Some(address) = (unsafe {
            er_game_base::mem::safe_read_usize(
                vtable + REQUEST_LOBBY_LIST_SLOT * size_of::<usize>(),
            )
        }) else {
            HUNT_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return 0;
        };
        match unsafe {
            er_hook::register_union_hook(
                address,
                request_lobby_list_hook as er_hook::UnionFn,
                &ORIG_REQUEST_LOBBY_LIST,
            )
        } {
            Ok(()) => {
                HUNT_HOOK_LIVE.store(1, Ordering::SeqCst);
                1
            }
            Err(status) => {
                crate::standalone_log(format_args!(
                    "hunt: could not hook RequestLobbyList: {status:?} -- hunt mode is INERT and \
                     every query will go out unfiltered"
                ));
                0
            }
        }
    }

    /// `(publishes, refusals)`, so a run can be judged without reading the log.
    #[must_use]
    pub fn tally() -> (usize, usize) {
        (
            PUBLISHES.load(Ordering::SeqCst),
            REFUSALS.load(Ordering::SeqCst),
        )
    }

    /// `(the detour is live, queries we narrowed)` -- the invader half of the same judgement.
    #[must_use]
    pub fn hunt_tally() -> (bool, usize) {
        (
            HUNT_HOOK_LIVE.load(Ordering::SeqCst) != 0,
            FILTERS_ADDED.load(Ordering::SeqCst),
        )
    }

    /// `(the detour is live, queries Seamless actually sent)`, as opposed to [`hunt_tally`]'s
    /// queries narrowed. With the detour not live, zero means nobody is counting.
    #[must_use]
    pub fn hunt_requests() -> (bool, usize) {
        (
            HUNT_HOOK_LIVE.load(Ordering::SeqCst) != 0,
            REQUESTS_SEEN.load(Ordering::SeqCst),
        )
    }
}

#[cfg(windows)]
pub use live::{
    LOBBY_KEY_NAME, advance_search_place, advertisement_key, advertisement_lobby,
    allow_band_climb_notice, band_rung, climb_band, current_block, hunt_requests, hunt_tally,
    install_advertisement_observer, install_hunt_hook, install_pool_filter_hook,
    matchmaking_interface, note_current_block, persona_name, publish_current_map,
    reapply_pool_if_toggled, report_persona_plumbing_once, reset_band, restart_search_ladder,
    seamless_available_key, seamless_band_key, seamless_match_key, stage_own_query,
    tallies as publish_tallies, tally,
};

/// Host-target stand-in: nobody is counting, so callers decline.
#[cfg(not(windows))]
#[must_use]
pub fn hunt_requests() -> (bool, usize) {
    (false, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunt_never_aims_at_a_location_the_user_excluded() {
        let block = 0x0f00_0000;
        assert_eq!(hunt_filter_value(true, &[block], &[block], None), None);
    }

    #[test]
    fn hunt_does_not_ask_for_the_block_the_player_is_standing_in_when_it_is_excluded() {
        let here = BlockKey::from_parts(60, 51, 36, 0);
        assert_eq!(
            hunt_filter_value(true, &[], &[here.raw()], Some(here)),
            None
        );
        // Un-excluded, the same input does hunt -- so the guard is the exclusion, not the fallback.
        assert_eq!(
            hunt_filter_value(true, &[], &[], Some(here)),
            Some("m60_51_36_00".to_string())
        );
    }

    #[test]
    fn one_mark_surviving_exclusion_is_still_a_single_unambiguous_target() {
        let keep = 0x0f00_0000;
        let drop = 0x3c35_3800;
        assert_eq!(
            hunt_filter_value(true, &[keep, drop], &[drop], None),
            Some(map_value(BlockKey::from_raw(keep)))
        );
    }

    #[test]
    fn every_mark_being_excluded_is_explained_rather_than_silently_unfiltered() {
        let a = 0x0f00_0000;
        let b = 0x3c35_3800;
        let why = hunt_refusal(true, &[a, b], &[a, b], None).expect("must explain");
        assert!(
            why.contains("excluded"),
            "the refusal has to name the cause: {why}"
        );
        assert_eq!(hunt_filter_value(true, &[a, b], &[a, b], None), None);
    }

    #[test]
    fn the_published_value_is_the_engines_own_map_spelling() {
        assert_eq!(
            map_value(BlockKey::from_parts(60, 51, 36, 0)),
            "m60_51_36_00"
        );
        // The DLC area.
        assert_eq!(
            map_value(BlockKey::from_parts(61, 46, 43, 0)),
            "m61_46_43_00"
        );
    }

    #[test]
    fn a_two_digit_index_survives_the_bcd_round_trip() {
        // The index byte is BCD-packed for overworld areas.
        let block = BlockKey::from_parts(60, 46, 39, 10);
        assert_eq!(map_value(block), "m60_46_39_10");
    }

    #[test]
    fn nothing_is_published_while_the_advertisement_is_already_correct() {
        let here = BlockKey::from_parts(60, 51, 36, 0);
        assert_eq!(pending_publish(Some(here), Some("m60_51_36_00")), None);
    }

    #[test]
    fn moving_to_another_map_republishes() {
        let there = BlockKey::from_parts(61, 46, 43, 0);
        assert_eq!(
            pending_publish(Some(there), Some("m60_51_36_00")),
            Some("m61_46_43_00".to_owned())
        );
    }

    #[test]
    fn the_first_publish_happens_with_nothing_recorded() {
        let here = BlockKey::from_parts(60, 51, 36, 0);
        assert_eq!(
            pending_publish(Some(here), None),
            Some("m60_51_36_00".to_owned())
        );
    }

    /// Losing the location must not retract it.
    #[test]
    fn an_unresolvable_location_publishes_nothing_rather_than_clearing() {
        assert_eq!(pending_publish(None, Some("m60_51_36_00")), None);
        assert_eq!(pending_publish(None, None), None);
    }

    /// This module's shipping code, comments and tests removed (a ban list must not match itself).
    fn product_code() -> String {
        let source = include_str!("lobby_publish.rs");
        let shipping = source
            .split_once("#[cfg(test)]")
            .map_or(source, |(before, _)| before);
        shipping
            .lines()
            .filter(|line| !line.trim_start().starts_with("//!"))
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Publishing our own key is permitted; writing or filtering on the two that decide mutual
    /// visibility is not (reading them changes nothing for anybody). `lobby_key` is touched only
    /// through the opt-in pool path, and `lobby_type` appears only in the marker declaration.
    #[test]
    fn the_keys_that_decide_visibility_are_read_but_never_written_here() {
        let code = product_code();
        // `pooled_lobby_key` returns `None` unless the user set `dll_users_only`, so every mention
        // of the key routes through it.
        let key_lines: Vec<&str> = code
            .lines()
            .filter(|line| line.contains("lobby_key") && !line.trim_start().starts_with("//"))
            .collect();
        assert!(
            !key_lines.is_empty(),
            "the pool substitution names lobby_key; if it no longer does, this guard is stale"
        );
        for line in &key_lines {
            let routed = line.contains("LOBBY_KEY_NAME")
                || line.contains("pooled_lobby_key")
                || line.contains("pooled_key_for");
            assert!(
                routed,
                "lobby_key may only be touched through the opt-in pool path, which fails closed \
                 when the user has not asked for it: {line}"
            );
        }
        assert!(
            code.contains("config.dll_users_only"),
            "the substitution must be gated on the user's own opt-in, never unconditional"
        );
        // `lobby_type` is permitted exactly once, as the marker the advertisement check reads.
        let mentions: Vec<&str> = code
            .lines()
            .filter(|line| line.contains("lobby_type"))
            .collect();
        assert_eq!(
            mentions.len(),
            1,
            "lobby_type may appear only in the marker declaration, found: {mentions:?}"
        );
        assert!(
            mentions[0].contains("ADVERTISEMENT_MARKER_KEY"),
            "the one lobby_type mention must be the read marker, not a write: {}",
            mentions[0]
        );
        // And the only key this module ever writes is its own.
        let writes: Vec<&str> = code
            .lines()
            .filter(|line| line.contains("write(iface"))
            .collect();
        for line in &writes {
            assert!(
                line.contains("key.as_ptr()"),
                "the publish call must write the key built from LOBBY_MAP_KEY: {line}"
            );
        }
        // Two write sites, pinned: `publish_current_map` (our keys) and `reapply_pool_if_toggled`
        // (the match key on an existing lobby).
        assert_eq!(
            writes.len(),
            2,
            "expected the map-key publish and the pool re-advertise, found: {writes:?}"
        );
        assert!(
            code.contains("fn reapply_pool_if_toggled"),
            "the second write site must be the toggle re-advertise, and it must stay gated on \
             ownership and on the user's own opt-in"
        );
    }

    /// Filtering may decline; it may never select a person by who is in a lobby.
    #[test]
    fn no_person_targeting_primitive_is_reachable_from_here() {
        let code = product_code();
        for banned in [
            "GetLobbyOwner",
            "GetLobbyMemberByIndex",
            "GetNumLobbyMembers",
            "GetLobbyByIndex",
        ] {
            assert!(
                !code.contains(&format!("{banned}(")),
                "{banned}: selecting by who is in a lobby targets someone who never opted in"
            );
        }
    }

    // -----------------------------------------------------------------------------------------
    // Hunt mode
    // -----------------------------------------------------------------------------------------

    const HERE: u32 = 0x3C_33_2B_00; // m60_51_43_00
    const THERE: u32 = 0x3D_2E_2B_00; // m61_46_43_00

    #[test]
    fn hunt_is_inert_until_the_user_asks_for_it() {
        let standing = BlockKey::from_raw(HERE);
        assert_eq!(hunt_filter_value(false, &[], &[], Some(standing)), None);
        assert_eq!(
            hunt_filter_value(false, &[THERE], &[], Some(standing)),
            None
        );
        assert_eq!(
            hunt_refusal(false, &[THERE, HERE], &[], Some(standing)),
            None
        );
    }

    #[test]
    fn with_nothing_marked_hunt_asks_for_where_you_are_standing() {
        let standing = BlockKey::from_raw(HERE);
        assert_eq!(
            hunt_filter_value(true, &[], &[], Some(standing)),
            Some("m60_51_43_00".to_owned())
        );
    }

    #[test]
    fn one_marked_location_is_the_one_asked_for() {
        let standing = BlockKey::from_raw(HERE);
        // The mark wins over where you stand.
        assert_eq!(
            hunt_filter_value(true, &[THERE], &[], Some(standing)),
            Some("m61_46_43_00".to_owned())
        );
    }

    /// Two locations would match nobody (one-value equality filters that and together), so hunt
    /// refuses and says why.
    #[test]
    fn several_marked_locations_refuse_rather_than_matching_nobody() {
        let standing = BlockKey::from_raw(HERE);
        assert_eq!(
            hunt_filter_value(true, &[HERE, THERE], &[], Some(standing)),
            None
        );
        let why = hunt_refusal(true, &[HERE, THERE], &[], Some(standing)).expect("explains itself");
        assert!(
            why.contains("no OR"),
            "the reason must name the real cause: {why}"
        );
        assert!(
            why.contains("Mark exactly one"),
            "and tell the user what to do instead: {why}"
        );
    }

    #[test]
    fn hunt_with_no_mark_and_no_readable_block_says_so_instead_of_filtering() {
        assert_eq!(hunt_filter_value(true, &[], &[], None), None);
        let why = hunt_refusal(true, &[], &[], None).expect("explains itself");
        assert!(
            why.contains("unfiltered"),
            "must say the search is unnarrowed: {why}"
        );
    }

    /// Host and invader must produce byte-identical strings or the equality filter never matches.
    #[test]
    fn the_hunted_value_is_spelled_exactly_as_the_published_one() {
        let block = BlockKey::from_raw(THERE);
        assert_eq!(
            hunt_filter_value(true, &[THERE], &[], None),
            Some(map_value(block))
        );
    }

    /// Our key must not be mistakable for one of Seamless's, in either direction.
    #[test]
    fn the_published_key_is_namespaced_away_from_seamless() {
        for theirs in ["lobby_", "ykssr_", "matchmaking_"] {
            assert!(
                !LOBBY_MAP_KEY.starts_with(theirs),
                "{LOBBY_MAP_KEY} collides with Seamless's own {theirs}* namespace"
            );
        }
        assert!(
            LOBBY_MAP_KEY.starts_with("er_"),
            "ours should be obviously ours"
        );
    }
}
