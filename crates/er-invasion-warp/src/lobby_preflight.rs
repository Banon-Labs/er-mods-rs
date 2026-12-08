//! One query that asks whether a location search is worth running at all: a nearby search is up to
//! 49 Steam queries at radius three, all wasted if nobody anywhere publishes a block id.
//!
//! Steam has no "this key exists" filter. `k_ELobbyComparisonNotEqual` against the empty string
//! behaves as one, which is undocumented and was measured live with both controls in one run
//! (2026-09-16, run br-20260916-235852-c2b4):
//!
//! ```text
//!   unfiltered control                                            50
//!   the advertisement pair, equality                              50
//!   POSITIVE  <advertisement key>            != ""                50
//!   the question  er_invasion_warp_map       != ""                 0
//!   NEGATIVE  a key nobody anywhere publishes != ""                 0
//! ```
//!
//! The positive control rules out "returns nothing", the negative "returns everything": a lobby that
//! never set the key does not match. `Verdict::NobodyPublishes` makes `hunt_target` return `None`
//! from the first round.
//!
//! [`live::arm_sweep`] answers a narrower question with the same machinery: one query per place in
//! the nearby ring (`er_invasion_warp_map` equal to that block). It ends the near half of `Both
//! near and far` once every place has answered zero.
//!
//! Requests and reads only: no join, no create, no lobby write, no game state.

#[cfg(windows)]
pub use live::{
    Nearby, Verdict, arm, arm_sweep, clear_sweep, end_search, found_host_band, is_armed, nearby,
    poll_band_query, send_band_query, sweep_is_idle, tick, verdict,
};

/// Host-side stand-ins, so the rest of the crate compiles under `cargo test` on Linux.
#[cfg(not(windows))]
mod host {
    /// What the pre-flight concluded.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Verdict {
        /// The query has not been answered yet, so the ladder should behave as it always has.
        Unknown,
        /// At least one host somewhere is publishing a block id, so narrowing can find somebody.
        SomebodyPublishes,
        /// Nobody anywhere is, so every block query would come back empty.
        NobodyPublishes,
    }

    /// What the neighbourhood sweep has established.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Nearby {
        /// No sweep has been armed, so nothing is known and nothing is claimed.
        Idle,
        /// Still asking.
        Asking {
            /// How many places have answered.
            answered: usize,
            /// How many places there are.
            total: usize,
        },
        /// Somebody is hosting in this place.
        Found(u32),
        /// Every place was asked and every one came back empty.
        Empty(usize),
    }
}

#[cfg(not(windows))]
pub use host::{Nearby, Verdict};

/// Host-side stub.
#[cfg(not(windows))]
pub fn arm_sweep(_blocks: &[u32]) {}

/// Host-side stub.
#[cfg(not(windows))]
pub fn clear_sweep() {}

/// Host-side stub: no sweep ran, so no host's band was read.
#[cfg(not(windows))]
#[must_use]
pub fn found_host_band() -> Option<String> {
    None
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn end_search() {}

/// Host-side stub: nothing was ever asked, so nothing is known.
#[cfg(not(windows))]
#[must_use]
pub fn nearby() -> Nearby {
    Nearby::Idle
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn arm() {}

/// Host-side stub.
#[cfg(not(windows))]
pub fn tick() {}

/// Host-side stub.
#[cfg(not(windows))]
#[must_use]
pub fn is_armed() -> bool {
    false
}

/// Host-side stub: nothing was ever asked, so nothing is known.
#[cfg(not(windows))]
#[must_use]
pub fn verdict() -> Verdict {
    Verdict::Unknown
}

#[cfg(windows)]
mod live {
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

    use crate::lobby_publish::{LOBBY_MAP_KEY, advertisement_key, matchmaking_interface};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const u8) -> isize;
        fn GetProcAddress(module: isize, name: *const u8) -> usize;
    }

    /// `void AddRequestLobbyListStringFilter(ISteamMatchmaking*, const char *key,
    /// const char *value, ELobbyComparison)`, the flat export (Valve's maintained ABI, as for
    /// `FRIENDS_PERSONA_NAME`), not vtable slot 5.
    type AddStringFilterFn = unsafe extern "system" fn(usize, *const u8, *const u8, i32);
    /// `void AddRequestLobbyListDistanceFilter(ISteamMatchmaking*, ELobbyDistanceFilter)`.
    type AddDistanceFilterFn = unsafe extern "system" fn(usize, i32);
    /// `void AddRequestLobbyListResultCountFilter(ISteamMatchmaking*, int)`.
    type AddResultCountFn = unsafe extern "system" fn(usize, i32);
    /// `SteamAPICall_t RequestLobbyList(ISteamMatchmaking*)`.
    type RequestLobbyListFn = unsafe extern "system" fn(usize) -> u64;
    /// `ISteamUtils* SteamAPI_SteamUtils_v010(void)`.
    type UtilsAccessor = unsafe extern "system" fn() -> usize;
    /// `bool IsAPICallCompleted(ISteamUtils*, SteamAPICall_t, bool *failed)`.
    type IsCompletedFn = unsafe extern "system" fn(usize, u64, *mut bool) -> bool;
    /// `bool GetAPICallResult(ISteamUtils*, SteamAPICall_t, void *out, int size, int expected,
    /// bool *failed)`.
    type GetResultFn = unsafe extern "system" fn(usize, u64, *mut u8, i32, i32, *mut bool) -> bool;
    /// `CSteamID GetLobbyByIndex(ISteamMatchmaking*, int)`, the id returned as its `uint64`.
    type GetLobbyByIndexFn = unsafe extern "system" fn(usize, i32) -> u64;
    /// `const char *GetLobbyData(ISteamMatchmaking*, CSteamID, const char *key)`. Steam owns the
    /// buffer and reuses it, so a value is copied out before the next call.
    type GetLobbyDataFn = unsafe extern "system" fn(usize, u64, *const u8) -> *const u8;
    /// `ISteamMatchmaking* SteamAPI_SteamMatchmaking_v009(void)`.
    type MatchmakingAccessor = unsafe extern "system" fn() -> usize;

    const UTILS_ACCESSOR: &str = "SteamAPI_SteamUtils_v010\0";
    const ADD_STRING_FILTER: &str = "SteamAPI_ISteamMatchmaking_AddRequestLobbyListStringFilter\0";
    const ADD_DISTANCE_FILTER: &str =
        "SteamAPI_ISteamMatchmaking_AddRequestLobbyListDistanceFilter\0";
    const ADD_RESULT_COUNT: &str =
        "SteamAPI_ISteamMatchmaking_AddRequestLobbyListResultCountFilter\0";
    const REQUEST_LOBBY_LIST: &str = "SteamAPI_ISteamMatchmaking_RequestLobbyList\0";
    const IS_API_CALL_COMPLETED: &str = "SteamAPI_ISteamUtils_IsAPICallCompleted\0";
    const GET_API_CALL_RESULT: &str = "SteamAPI_ISteamUtils_GetAPICallResult\0";
    const MATCHMAKING_ACCESSOR: &str = "SteamAPI_SteamMatchmaking_v009\0";
    const GET_LOBBY_BY_INDEX: &str = "SteamAPI_ISteamMatchmaking_GetLobbyByIndex\0";
    const GET_LOBBY_DATA: &str = "SteamAPI_ISteamMatchmaking_GetLobbyData\0";

    /// A lobby value is capped by Steam at `k_cubChatMetadataMax`. The walk stops at the
    /// terminator; this only bounds an unterminated buffer.
    const LOBBY_VALUE_MAX: usize = 8192;

    /// `k_ELobbyComparisonNotEqual`, from `steamclientpublic.h`: the existence test's operator.
    const COMPARISON_NOT_EQUAL: i32 = 3;
    /// `k_ELobbyComparisonEqual`, for the advertisement pair.
    const COMPARISON_EQUAL: i32 = 0;
    /// `k_ELobbyDistanceFilterWorldwide`: Steam's regional default could turn "somebody publishes"
    /// into a false "nobody", which switches the ladder off.
    const DISTANCE_WORLDWIDE: i32 = 3;
    /// One result is enough: the question is whether the set is empty.
    const RESULT_COUNT: i32 = 1;

    /// `LobbyMatchList_t::k_iCallback` -- `k_iSteamMatchmakingCallbacks` (500) plus 10. The struct
    /// is one `uint32 m_nLobbiesMatching`.
    const LOBBY_MATCH_LIST_CALLBACK: i32 = 510;
    const LOBBY_MATCH_LIST_SIZE: i32 = 4;

    /// The empty string the existence test compares against (`send_query` terminates it).
    const EMPTY_VALUE: &str = "";

    /// Nothing has been asked.
    const STAGE_IDLE: usize = 0;
    /// A search wants an answer and the query has not gone out yet.
    const STAGE_WANTED: usize = 1;
    /// The query is out; `CALL` holds its handle.
    const STAGE_SENT: usize = 2;
    /// Steam answered; `MATCHING` holds the count.
    const STAGE_ANSWERED: usize = 3;

    static STAGE: AtomicUsize = AtomicUsize::new(STAGE_IDLE);
    static CALL: AtomicU64 = AtomicU64::new(0);
    static MATCHING: AtomicU32 = AtomicU32::new(0);
    static SAID: AtomicUsize = AtomicUsize::new(0);

    /// Set once the question has ever been answered, so the idle asker stops (a failed collect also
    /// returns `STAGE` to idle).
    static MATCHING_SEEN: AtomicUsize = AtomicUsize::new(0);

    /// How many times the idle asker has armed the question this process.
    static IDLE_ASKS: AtomicUsize = AtomicUsize::new(0);

    /// Attempts allowed before the idle asker gives up (one try would lose the answer to a
    /// transient).
    const MAX_IDLE_ASKS: usize = 8;

    /// What the pre-flight concluded.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Verdict {
        /// The query has not been answered yet, so the ladder behaves as it always has (never
        /// "assume nobody").
        Unknown,
        /// At least one host somewhere is publishing a block id, so narrowing can find somebody.
        SomebodyPublishes,
        /// Nobody anywhere is, so every block query would come back empty.
        NobodyPublishes,
    }

    fn export(name: &str) -> Option<usize> {
        let module = unsafe { GetModuleHandleA(c"steam_api64.dll".as_ptr().cast()) };
        if module == 0 {
            return None;
        }
        let address = unsafe { GetProcAddress(module, name.as_ptr()) };
        (address != 0).then_some(address)
    }

    fn utils() -> Option<usize> {
        let accessor = export(UTILS_ACCESSOR)?;
        let iface = unsafe { core::mem::transmute::<usize, UtilsAccessor>(accessor)() };
        (iface != 0).then_some(iface)
    }

    fn matchmaking() -> Option<usize> {
        let accessor = export(MATCHMAKING_ACCESSOR)?;
        let iface = unsafe { core::mem::transmute::<usize, MatchmakingAccessor>(accessor)() };
        (iface != 0).then_some(iface)
    }

    /// One lobby a finished query named, with the keys this mod publishes already read off it.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct FoundLobby {
        /// The lobby's own `CSteamID`, which is what a join is addressed to.
        pub id: u64,
        /// `er_invasion_warp_map` -- the block the host is standing in.
        pub map: String,
        /// `er_invasion_warp_effects` -- what invading them would be like.
        pub effects: String,
        /// Seamless's `lobby_key`. A host whose key differs is in another param pool.
        pub lobby_key: String,
        /// Seamless's `<level band>_<weapon band>` pair, as this host publishes it (compared for
        /// equality, so a search can ask for it directly).
        pub band: String,
    }

    /// Read one key off a lobby, copying Steam's reused buffer before the next call.
    fn lobby_value(iface: usize, read: GetLobbyDataFn, lobby: u64, key: &str) -> String {
        let name = format!("{key}\0");
        // SAFETY: an export resolved by name, called with the interface singleton, a lobby id the
        // caller took from `GetLobbyByIndex`, and a terminated key that outlives the call.
        let raw = unsafe { read(iface, lobby, name.as_ptr()) };
        if raw.is_null() {
            return String::new();
        }
        let mut bytes = Vec::new();
        for offset in 0..LOBBY_VALUE_MAX {
            // SAFETY: walking a terminated C string Steam owns, bounded by the cap above.
            let byte = unsafe { *raw.add(offset) };
            if byte == 0 {
                break;
            }
            bytes.push(byte);
        }
        // Another player's client wrote these bytes; display and comparison text only.
        // UTF-8 Lossy: one malformed byte must not discard the whole host.
        String::from_utf8_lossy(&bytes).into_owned()
    }

    // Seamless's band and availability key names are learned by `lobby_publish`
    // (`seamless_band_key`, `seamless_available_key`); until then a query needing one is not sent.

    /// The band the host the sweep found publishes, when there is one and it is band-shaped.
    #[must_use]
    pub fn found_host_band() -> Option<String> {
        with_sweep(|slot| {
            let sweep = slot.as_ref()?;
            sweep.found?;
            sweep
                .lobbies
                .iter()
                .map(|lobby| lobby.band.clone())
                .find(|band| er_invasion_warp_core::band_ladder::looks_like_band(band))
        })
    }

    /// Whether any of these lobbies still advertises as available; `true` when the answer cannot be
    /// read, since failing to ask is no evidence the host has gone.
    #[must_use]
    pub fn host_is_still_advertising(lobbies: &[u64]) -> bool {
        if lobbies.is_empty() {
            return true;
        }
        let Some(iface) = matchmaking() else {
            return true;
        };
        let Some(get_data) = export(GET_LOBBY_DATA) else {
            return true;
        };
        let Some(available_key) = crate::lobby_publish::seamless_available_key() else {
            return true;
        };
        // SAFETY: an export resolved by name from a module that is loaded.
        let read = unsafe { core::mem::transmute::<usize, GetLobbyDataFn>(get_data) };
        lobbies
            .iter()
            .any(|id| lobby_value(iface, read, *id, &available_key) == "true")
    }

    /// Fetch the lobbies a finished query matched, with their keys. Proven live
    /// (`scripts/er-prove-lobby-handoff.py` at bfd44e77, run `br-20260918-003310-606c`): the
    /// same flat exports in the same sequence returned lobby `109775241801277563` carrying
    /// `er_invasion_warp_map = m61_48_45_00` and `er_invasion_warp_effects = allow_invaders`.
    #[must_use]
    pub fn fetch_lobbies(matching: u32) -> Vec<FoundLobby> {
        let Some(iface) = matchmaking() else {
            return Vec::new();
        };
        let (Some(by_index), Some(get_data)) = (export(GET_LOBBY_BY_INDEX), export(GET_LOBBY_DATA))
        else {
            return Vec::new();
        };
        // SAFETY: two exports resolved by name from a module that is loaded.
        let by_index = unsafe { core::mem::transmute::<usize, GetLobbyByIndexFn>(by_index) };
        // SAFETY: as above.
        let read = unsafe { core::mem::transmute::<usize, GetLobbyDataFn>(get_data) };
        let band_key = crate::lobby_publish::seamless_band_key();

        let mut found = Vec::new();
        for index in 0..matching.min(RESULT_COUNT.unsigned_abs()) {
            let Ok(index) = i32::try_from(index) else {
                break;
            };
            // SAFETY: the index is below the count Steam reported for this very query.
            let id = unsafe { by_index(iface, index) };
            if id == 0 {
                continue;
            }
            found.push(FoundLobby {
                id,
                map: lobby_value(iface, read, id, crate::lobby_publish::LOBBY_MAP_KEY),
                effects: lobby_value(
                    iface,
                    read,
                    id,
                    crate::lobby_publish::LOBBY_HOST_EFFECTS_KEY,
                ),
                lobby_key: lobby_value(iface, read, id, crate::lobby_publish::LOBBY_KEY_NAME),
                band: band_key
                    .as_deref()
                    .map_or_else(String::new, |key| lobby_value(iface, read, id, key)),
            });
        }
        found
    }

    /// Say whether the hosts the sweep found are in a pool this player's search can reach. Not by
    /// joining: a bare `JoinLobby` arrives as a co-op guest (measured; the proven join chain is in
    /// `scripts/frida/hand-lobby-to-seamless.js` at bfd44e77). `GetLobbyData` needs no
    /// membership (all nine of a live host's keys read from outside), and Seamless compares
    /// `lobby_key` for equality against `lobby_publish::seamless_match_key`.
    fn report_found_lobbies() {
        let lobbies = with_sweep(|slot| {
            slot.as_ref()
                .map(|sweep| sweep.lobbies.clone())
                .unwrap_or_default()
        });
        if lobbies.is_empty() {
            crate::standalone_log(format_args!(
                "sweep: the place answered with a host but no lobby came back from \
                 `GetLobbyByIndex`, so there is nothing to read. The count and the entries \
                 disagreeing means the query was superseded between the two calls."
            ));
            return;
        }
        let ours = crate::lobby_publish::seamless_match_key();
        for lobby in lobbies {
            match ours.as_deref() {
                Some(mine) if mine == lobby.lobby_key => {
                    crate::standalone_log(format_args!(
                        "sweep: lobby {} is in this player's pool -- map={} effects={} \
                         lobby_key={}. The search can return this host, so a failure to connect \
                         from here is not a matchmaking-pool failure.",
                        lobby.id,
                        lobby.map,
                        lobby.effects,
                        head(&lobby.lobby_key)
                    ));
                }
                Some(mine) => {
                    crate::standalone_log(format_args!(
                        "sweep: lobby {} is unreachable -- its `lobby_key` is {} and this game \
                         searches for {}. Seamless compares that key for equality, so this host \
                         answers the sweep's count and can never answer the search that follows. \
                         The two players are running different mod sets; nothing on this side \
                         fixes it.",
                        lobby.id,
                        head(&lobby.lobby_key),
                        head(mine)
                    ));
                }
                None => {
                    crate::standalone_log(format_args!(
                        "sweep: lobby {} publishes `lobby_key` {}, and this game has not written \
                         one of its own yet, so the pools cannot be compared. Seamless computes \
                         its key when a search starts; before that there is nothing recorded to \
                         compare against.",
                        lobby.id,
                        head(&lobby.lobby_key)
                    ));
                }
            }
        }
    }

    /// The readable head of a 64-character key, for a log line carrying two of them.
    fn head(key: &str) -> &str {
        &key[..key.len().min(12)]
    }

    /// Ask the question. Idempotent: an answer in hand is kept (it changes only when somebody else
    /// installs this mod and opens their world).
    pub fn arm() {
        let _ =
            STAGE.compare_exchange(STAGE_IDLE, STAGE_WANTED, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Whether a question is outstanding or answered, for a caller reporting what it is waiting on.
    #[must_use]
    pub fn is_armed() -> bool {
        STAGE.load(Ordering::SeqCst) != STAGE_IDLE
    }

    /// What the pre-flight concluded, for the ladder to act on.
    #[must_use]
    pub fn verdict() -> Verdict {
        if STAGE.load(Ordering::SeqCst) != STAGE_ANSWERED {
            return Verdict::Unknown;
        }
        if MATCHING.load(Ordering::SeqCst) == 0 {
            Verdict::NobodyPublishes
        } else {
            Verdict::SomebodyPublishes
        }
    }

    /// Send the query, or collect its answer. Call once per game tick (the game task already pumps
    /// Steam callbacks, so the handle is polled through `ISteamUtils`).
    pub fn tick() {
        ask_once_while_nothing_is_searching();
        match STAGE.load(Ordering::SeqCst) {
            STAGE_WANTED => send(),
            STAGE_SENT => collect(),
            _ => {}
        }
        // One `RequestLobbyList` in flight at a time on one `ISteamMatchmaking`: the second request
        // wins (run br-20260917-163602-8eb6: pre-flight and a sweep place `since_previous_ms: 0`,
        // pre-flight lost three of three). The sweep also yields to Seamless's own query
        // (`session_is_idle`). Run `br-20260918-000408-dc85`, host reachable throughout, with the
        // sweep asking through Seamless's search:
        //
        // ```text
        // her lobby, on the exact query Seamless sends   matching=1  (er-lobby-search-proof.py)
        // Seamless calls to GetLobbyData / JoinLobby     0           (invasion-connect-probe.js)
        // outbound P2P packets                          0
        // cycles                                        0x0e -> 0x0f -> 0x12 -> 15s -> 0x0e
        // ```
        //
        // So the sweep walks its ring only while nothing is searching.
        let stage = STAGE.load(Ordering::SeqCst);
        if stage != STAGE_WANTED
            && stage != STAGE_SENT
            && crate::local_invasion_filter::session_is_idle()
        {
            // The band census is the third asker; the sweep keeps priority.
            if !crate::band_census::in_flight() {
                walk_the_ring_while_nothing_is_searching();
                sweep_tick();
            }
            if crate::band_census::in_flight() || sweep_is_idle() {
                crate::band_census::tick();
            }
        }
        hand_over_when_the_neighbourhood_is_empty();
    }

    /// Ask the existence question while the session is idle, once per session: a pre-flight sent
    /// into a live search does not come back (run br-20260917-164642-cf98, three of three).
    /// Retried up to [`MAX_IDLE_ASKS`] while Steam is unresolvable.
    fn ask_once_while_nothing_is_searching() {
        if STAGE.load(Ordering::SeqCst) != STAGE_IDLE {
            return;
        }
        // Only with no ring armed.
        if !matches!(nearby(), Nearby::Idle) {
            return;
        }
        if MATCHING_SEEN.load(Ordering::SeqCst) != 0 {
            return;
        }
        let attempts = IDLE_ASKS.fetch_add(1, Ordering::SeqCst) + 1;
        if attempts > MAX_IDLE_ASKS {
            return;
        }
        arm();
        if attempts == 1 {
            crate::standalone_log(format_args!(
                "preflight: asking the block-id existence question while nothing is searching. A \
                 search issues its own RequestLobbyList and a pre-flight sent into one does not \
                 come back, so this is asked here instead of when an item is used -- once per \
                 session, at most {MAX_IDLE_ASKS} attempts if Steam is not resolvable yet."
            ));
        }
    }

    /// The near/far boundary, taken on the game task (see
    /// `local_invasion_filter::hand_off_to_seamless`). Self-limiting: the handover clears the sweep.
    fn hand_over_when_the_neighbourhood_is_empty() {
        if !crate::local_invasion_filter::finger_reach_is_near_and_far() {
            return;
        }
        let Nearby::Empty(asked) = nearby() else {
            return;
        };
        crate::local_invasion_filter::hand_off_to_seamless(&format!(
            "all {asked} nearby place(s) answered zero, so the near half of `Both near and far` is \
             over and the far half is Seamless's own search"
        ));
    }

    /// Build one lobby query out of the filters given, send it, and hand back its handle. Always
    /// worldwide, plus Seamless's advertisement pair when known and its match key. The filter
    /// strings live in buffers that outlive `RequestLobbyList`, which consumes them.
    fn send_query(filters: &[(&str, &str, i32)], result_count: i32) -> Option<u64> {
        // Held until the request consumes the filters; also tells the hunt detour this is ours.
        let _own = crate::lobby_publish::stage_own_query();
        let iface = matchmaking_interface()?;
        let add_string = export(ADD_STRING_FILTER)?;
        let add_distance = export(ADD_DISTANCE_FILTER)?;
        let add_count = export(ADD_RESULT_COUNT)?;
        let request = export(REQUEST_LOBBY_LIST)?;
        let mut terminated: Vec<(Vec<u8>, Vec<u8>, i32)> = Vec::new();
        if let Some(key) = advertisement_key() {
            let mut key = key;
            key.push(0);
            let mut value = crate::lobby_publish::ADVERTISEMENT_MARKER_VALUE
                .as_bytes()
                .to_vec();
            value.push(0);
            terminated.push((key, value, COMPARISON_EQUAL));
        }
        // Seamless's own match key, so this counts only the population its search can return:
        // `lobby_key` is `INFERRED` a SHA-256 over the loaded param tables, filtered with
        // `k_ELobbyComparisonEqual`, so a host with other mods is unreachable. Absent rather than
        // blank before it is known (an empty value is a pool nobody is in).
        if let Some(key) = crate::lobby_publish::seamless_match_key() {
            terminated.push((
                format!("{}\0", crate::lobby_publish::LOBBY_KEY_NAME).into_bytes(),
                format!("{key}\0").into_bytes(),
                COMPARISON_EQUAL,
            ));
        }
        for (key, value, comparison) in filters {
            terminated.push((
                format!("{key}\0").into_bytes(),
                format!("{value}\0").into_bytes(),
                *comparison,
            ));
        }
        // SAFETY: four exports resolved by name from a module that is loaded, called with the
        // process-wide interface singleton and pointers into buffers that outlive the request.
        let call = unsafe {
            core::mem::transmute::<usize, AddDistanceFilterFn>(add_distance)(
                iface,
                DISTANCE_WORLDWIDE,
            );
            core::mem::transmute::<usize, AddResultCountFn>(add_count)(iface, result_count);
            let add_string = core::mem::transmute::<usize, AddStringFilterFn>(add_string);
            for (key, value, comparison) in &terminated {
                add_string(iface, key.as_ptr(), value.as_ptr(), *comparison);
            }
            core::mem::transmute::<usize, RequestLobbyListFn>(request)(iface)
        };
        drop(terminated);
        Some(call)
    }

    /// What a sent query has come back with.
    enum Answer {
        /// Steam has not answered yet.
        Pending,
        /// The call did not come back. Not an answer of zero.
        Failed,
        /// This many lobbies matched.
        Count(u32),
    }

    fn poll_query(call: u64) -> Answer {
        let Some(utils) = utils() else {
            return Answer::Pending;
        };
        let (Some(completed), Some(result)) =
            (export(IS_API_CALL_COMPLETED), export(GET_API_CALL_RESULT))
        else {
            return Answer::Pending;
        };
        let mut failed = false;
        // SAFETY: two exports resolved by name, called with the utils singleton and a handle the
        // sender stored, writing only into locals.
        let done = unsafe {
            core::mem::transmute::<usize, IsCompletedFn>(completed)(utils, call, &raw mut failed)
        };
        if !done {
            return Answer::Pending;
        }
        let mut payload = [0u8; LOBBY_MATCH_LIST_SIZE as usize];
        // SAFETY: the buffer is exactly the size the callback declares, and the expected id names
        // the struct Steam will write.
        let ok = unsafe {
            core::mem::transmute::<usize, GetResultFn>(result)(
                utils,
                call,
                payload.as_mut_ptr(),
                LOBBY_MATCH_LIST_SIZE,
                LOBBY_MATCH_LIST_CALLBACK,
                &raw mut failed,
            )
        };
        if !ok || failed {
            return Answer::Failed;
        }
        Answer::Count(u32::from_le_bytes(payload))
    }

    /// Ask for every open host in this player's pool publishing one band value, and in one
    /// `ykssr_dlc` half of it when `dlc` names one, for `crate::band_census`. `None` until this
    /// ersc.dll has shown its key names (a turn not yet taken, not an empty band).
    pub fn send_band_query(band: &str, dlc: Option<&str>) -> Option<u64> {
        let (Some(band_key), Some(available_key)) = (
            crate::lobby_publish::seamless_band_key(),
            crate::lobby_publish::seamless_available_key(),
        ) else {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                crate::standalone_log(format_args!(
                    "band-census: not counting yet -- this ersc.dll has not named its band and \
                     availability keys (2.0.x hashes them per build). Its own search filter or an \
                     open world's lobby names them, and counting starts then."
                ));
            }
            return None;
        };
        let mut filters = vec![
            (band_key.as_str(), band, COMPARISON_EQUAL),
            (available_key.as_str(), "true", COMPARISON_EQUAL),
        ];
        if let Some(dlc) = dlc {
            filters.push(("ykssr_dlc", dlc, COMPARISON_EQUAL));
        }
        send_query(
            &filters,
            er_invasion_warp_core::band_census::RESULT_COUNT_REQUEST,
        )
    }

    /// Collect a band query: `None` while Steam has not answered, else the lobby ids it returned
    /// or [`er_invasion_warp_core::band_census::Answer::Failed`].
    #[must_use]
    pub fn poll_band_query(call: u64) -> Option<er_invasion_warp_core::band_census::Answer> {
        use er_invasion_warp_core::band_census::Answer as Census;
        match poll_query(call) {
            Answer::Pending => None,
            Answer::Failed => Some(Census::Failed),
            Answer::Count(matching) => Some(Census::Lobbies(lobby_ids(matching))),
        }
    }

    /// The ids of the lobbies a finished query returned, in Steam's order.
    fn lobby_ids(matching: u32) -> Vec<u64> {
        let Some(iface) = matchmaking() else {
            return Vec::new();
        };
        let Some(by_index) = export(GET_LOBBY_BY_INDEX) else {
            return Vec::new();
        };
        // SAFETY: an export resolved by name from a module that is loaded.
        let by_index = unsafe { core::mem::transmute::<usize, GetLobbyByIndexFn>(by_index) };
        (0..matching)
            .filter_map(|index| i32::try_from(index).ok())
            // SAFETY: the index is below the count Steam reported for this very query.
            .map(|index| unsafe { by_index(iface, index) })
            .filter(|id| *id != 0)
            .collect()
    }

    /// Whether the neighbourhood sweep has nothing to send or collect. The census asks only then,
    /// so the two never have requests in flight on one interface at once.
    #[must_use]
    pub fn sweep_is_idle() -> bool {
        matches!(sweep_work(), Work::Idle)
    }

    fn send() {
        let Some(call) = send_query(
            &[(LOBBY_MAP_KEY, EMPTY_VALUE, COMPARISON_NOT_EQUAL)],
            RESULT_COUNT,
        ) else {
            return;
        };
        CALL.store(call, Ordering::SeqCst);
        STAGE.store(STAGE_SENT, Ordering::SeqCst);
    }

    fn collect() {
        let matching = match poll_query(CALL.load(Ordering::SeqCst)) {
            Answer::Pending => return,
            // Back to idle, so the next search asks again.
            Answer::Failed => {
                STAGE.store(STAGE_IDLE, Ordering::SeqCst);
                crate::standalone_log(format_args!(
                    "preflight: the block-id existence query did not come back, so nothing is \
                     concluded and the next search asks again"
                ));
                return;
            }
            Answer::Count(matching) => matching,
        };
        MATCHING.store(matching, Ordering::SeqCst);
        MATCHING_SEEN.store(1, Ordering::SeqCst);
        STAGE.store(STAGE_ANSWERED, Ordering::SeqCst);
        // Abandon a known-empty ring here, when the answer arrives (`queue_the_places_being_searched`
        // checks `verdict()` too, but on a first use the query has not been sent yet). An empty
        // sweep reports `Empty(0)`, which `hand_over_when_the_neighbourhood_is_empty` waits for.
        // Never for `Nearby only`, which has no far half and keeps cycling its ring.
        if matching == 0
            && !matches!(nearby(), Nearby::Idle)
            && !crate::local_invasion_filter::finger_reach_is_nearby_only()
        {
            clear_sweep();
            arm_sweep(&[]);
            crate::local_invasion_filter::search_banner::clear();
            crate::local_invasion_filter::banner::announce_nothing_to_search(
                true,
                crate::local_invasion_filter::finger_reach_is_nearby_only(),
            );
            crate::standalone_log(format_args!(
                "preflight: dropped the armed nearby ring -- nobody anywhere publishes a block \
                 id, so every one of its queries is known empty before it is sent. The place \
                 queue is cleared rather than recited and the search widens now."
            ));
        }
        if SAID.swap(1, Ordering::SeqCst) == 0 {
            crate::standalone_log(format_args!(
                "preflight: {matching} host(s) anywhere publish a block id under \
                 `{LOBBY_MAP_KEY}`. {} Measured with both controls on 2026-09-16: a key every \
                 host carries answered 50 and a key nobody carries answered 0, so a zero here is \
                 an empty set rather than a filter that matches nothing.",
                if matching == 0 {
                    "So the nearby ring would be 49 empty queries and is skipped -- the search \
                     goes straight out with Seamless's own shape."
                } else {
                    "So narrowing to a location can find somebody, and the ring is walked."
                }
            ));
        }
    }

    // ---------------------------------------------------------------------------------------
    // The neighbourhood sweep
    // ---------------------------------------------------------------------------------------

    /// One query per nearby place, so "there is nobody nearby" is measured: the answer decides where
    /// the search points and when the near half is over. The ladder moves one rung per failed
    /// attempt (most of a minute each), so it could never exhaust 49 places; a sweep asks them in
    /// seconds.
    struct Sweep {
        /// Which sweep this is; a late answer for a replaced sweep is dropped.
        generation: u64,
        /// The ring, in the order the banner recites it.
        blocks: Vec<u32>,
        /// Which place the outstanding query is about, and how far the sweep has got.
        next: usize,
        /// The query in flight, if one is.
        call: Option<u64>,
        /// The first place found with somebody in it. The sweep stops there.
        found: Option<u32>,
        /// The lobbies that place's query actually named, keys and all.
        lobbies: Vec<FoundLobby>,
        /// How many places came back with an answer.
        answered: usize,
        /// Whether there is anything left to ask.
        finished: bool,
    }

    static SWEEP: std::sync::Mutex<Option<Sweep>> = std::sync::Mutex::new(None);
    static SWEEP_GENERATION: AtomicU64 = AtomicU64::new(0);

    /// What the sweep has established about the neighbourhood.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Nearby {
        /// No sweep has been armed, so nothing is known and nothing is claimed.
        Idle,
        /// Still asking.
        Asking {
            /// How many places have answered.
            answered: usize,
            /// How many places there are.
            total: usize,
        },
        /// Somebody is hosting in this place.
        Found(u32),
        /// Every place was asked and every one came back empty; carries how many were asked.
        Empty(usize),
    }

    fn with_sweep<T>(f: impl FnOnce(&mut Option<Sweep>) -> T) -> T {
        let mut guard = match SWEEP.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        f(&mut guard)
    }

    /// Ask about every one of these places, in this order, replacing any sweep still running.
    pub fn arm_sweep(blocks: &[u32]) {
        let total = blocks.len();
        // A sweep that found a host is not re-armed for any ring (run `br-20260918-225557-5fc3`: a
        // ring rebuilt from 3 to 11 places replaced the hit `m32_02_00_00`, and every later query
        // asked an overworld tile). A stale hit is dropped by
        // `failed_cycle::advance_place_on_failed_cycle` after `CYCLES_BEFORE_THE_SWEEP_IS_STALE`,
        // or here when the host no longer advertises: a closed world leaves its lobby readable with
        // the availability key `false` (lobby `109775241925634276`, 2026-09-18).
        let found = with_sweep(|slot| {
            let sweep = slot.as_ref()?;
            let block = sweep.found?;
            Some((
                block,
                sweep
                    .lobbies
                    .iter()
                    .map(|lobby| lobby.id)
                    .collect::<Vec<_>>(),
            ))
        });
        let found = match found {
            Some((block, lobbies)) if host_is_still_advertising(&lobbies) => Some(block),
            Some((block, _)) => {
                crate::standalone_log(format_args!(
                    "sweep: the host this search was pointed at, in {}, no longer advertises as \
                     available, so the hit is dropped and the {total}-place ring is armed. A closed \
                     world leaves its lobby readable with the availability flag cleared, which is \
                     why the id being resolvable is not evidence that anybody is in it.",
                    crate::lobby_publish::map_value(
                        er_invasion_warp_core::invasion_warp::BlockKey::from_raw(block)
                    )
                ));
                clear_sweep();
                None
            }
            None => None,
        };
        if let Some(block) = found {
            crate::standalone_log(format_args!(
                "sweep: a host is already known to be in {} and the search is pointed there, so \
                 this {total}-place ring is not armed over the top of it. Rebuilding the ring used \
                 to replace the answer, and every query after that asked a tile the host was not \
                 in. A hit that goes stale is dropped by the failed-cycle counter, not by a ring \
                 that happened to grow.",
                crate::lobby_publish::map_value(
                    er_invasion_warp_core::invasion_warp::BlockKey::from_raw(block)
                )
            ));
            return;
        }
        // An identical ring keeps the walk already done: the finger arms the sweep on the frame
        // the search starts, and the session is never idle again (run `br-20260918-020159-9b03`).
        let reused = with_sweep(|slot| match slot.as_ref() {
            Some(sweep) if sweep.blocks == blocks => Some((sweep.answered, sweep.finished)),
            _ => None,
        });
        if let Some((answered, finished)) = reused {
            crate::standalone_log(format_args!(
                "sweep: the ring of {total} nearby place(s) is already the one being walked -- \
                 {answered} answered, finished={finished} -- so those answers are kept rather \
                 than asked again from the start. Re-arming here is what used to delete the walk \
                 the idle ticks had done."
            ));
            return;
        }
        let generation = SWEEP_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        with_sweep(|slot| {
            *slot = Some(Sweep {
                generation,
                blocks: blocks.to_vec(),
                next: 0,
                call: None,
                found: None,
                lobbies: Vec::new(),
                answered: 0,
                finished: total == 0,
            });
        });
        crate::standalone_log(format_args!(
            "sweep: armed for {total} nearby place(s) -- one lobby query each, asking which of \
             them has a host in it. Nothing is published and no game state is touched."
        ));
    }

    /// The tile the idle walk last drew a ring around, or [`NO_CENTRE`] if it has not run.
    static PREWALK_CENTRE: AtomicU32 = AtomicU32::new(NO_CENTRE);

    /// Whether the ring now being walked was built with the world map's legacy table in hand (a ring
    /// built before it exists is one block in a legacy dungeon).
    static PREWALK_USED_LEGACY_TABLE: AtomicBool = AtomicBool::new(false);

    /// Not a block id (packed `mAA_BB_CC_DD` bytes cannot be all ones), and distinct from the zero
    /// `current_block` uses for unreadable.
    const NO_CENTRE: u32 = u32::MAX;

    /// Keep a ring armed around wherever the player is standing, while nothing is searching, so the
    /// neighbourhood is mapped before an item is used and `hunt_target` can pick the near or far
    /// half on the first query. Re-armed when the centre tile changes or the legacy table arrives.
    fn walk_the_ring_while_nothing_is_searching() {
        let Some(here) = crate::lobby_publish::current_block() else {
            return;
        };
        let here = here.raw();
        // Rebuild once the legacy table is readable (`authoritative_view_model` is live for the
        // whole loaded world).
        let table_now = !crate::map_hooks::legacy_regions_for_search().is_empty();
        let table_before = PREWALK_USED_LEGACY_TABLE.swap(table_now, Ordering::SeqCst);
        let table_arrived = table_now && !table_before;
        if PREWALK_CENTRE.swap(here, Ordering::SeqCst) == here && !table_arrived {
            return;
        }
        let radius = crate::local_invasion_filter::current_config_snapshot()
            .map_or(1, |config| config.prefilter_radius);
        let ring = crate::local_invasion_filter::search_banner::nearby_ring(here, radius);
        if table_arrived {
            crate::standalone_log(format_args!(
                "sweep: the world map's legacy table became readable, so the ring around the block \
                 already being walked is rebuilt -- {} place(s) now. Built before the world map \
                 exists, a ring in a legacy dungeon is the one block the player stands in, and the \
                 walk only re-arms when they move.",
                ring.len()
            ));
        }
        arm_sweep(&ring);
    }

    /// Forget the sweep (it never joins a lobby, so nothing else is left behind).
    pub fn clear_sweep() {
        with_sweep(|slot| *slot = None);
        // Let the idle walk re-arm around the tile the player is already standing in.
        PREWALK_CENTRE.store(NO_CENTRE, Ordering::SeqCst);
    }

    /// Forget the sweep and the band rung together, for a search that is over. [`clear_sweep`]
    /// alone is called between rungs, which must survive it.
    pub fn end_search() {
        clear_sweep();
        crate::lobby_publish::reset_band();
    }

    /// What the sweep knows, for the ladder to point at and for the far half to wait on.
    #[must_use]
    pub fn nearby() -> Nearby {
        with_sweep(|slot| match slot.as_ref() {
            None => Nearby::Idle,
            Some(sweep) => match sweep.found {
                Some(block) => Nearby::Found(block),
                None if sweep.finished => Nearby::Empty(sweep.answered),
                None => Nearby::Asking {
                    answered: sweep.answered,
                    total: sweep.blocks.len(),
                },
            },
        })
    }

    /// What this tick has to do, decided under the sweep's lock and done outside it: the hunt
    /// detour takes the staging lock then `SWEEP` (via [`nearby`]), so sending under `SWEEP` would
    /// invert the order and deadlock.
    enum Work {
        /// Nothing to do this tick.
        Idle,
        /// Ask about this place.
        Send {
            generation: u64,
            index: usize,
            block: u32,
        },
        /// Collect the answer about this place.
        Poll {
            generation: u64,
            index: usize,
            call: u64,
        },
    }

    /// What the sweep decided this tick, acted on after the lock is dropped.
    enum Outcome {
        Nothing,
        Found(u32),
        Empty(usize),
    }

    fn sweep_work() -> Work {
        with_sweep(|slot| {
            let Some(sweep) = slot.as_ref() else {
                return Work::Idle;
            };
            if sweep.finished {
                return Work::Idle;
            }
            match (sweep.call, sweep.blocks.get(sweep.next).copied()) {
                (Some(call), _) => Work::Poll {
                    generation: sweep.generation,
                    index: sweep.next,
                    call,
                },
                (None, Some(block)) => Work::Send {
                    generation: sweep.generation,
                    index: sweep.next,
                    block,
                },
                // An empty ring, already marked finished by `arm_sweep`.
                (None, None) => Work::Idle,
            }
        })
    }

    /// Reach the sweep this work belongs to, or nothing if it has been replaced or cleared.
    fn with_this_sweep<T>(
        generation: u64,
        index: usize,
        f: impl FnOnce(&mut Sweep) -> T,
    ) -> Option<T> {
        with_sweep(|slot| {
            let sweep = slot.as_mut()?;
            (sweep.generation == generation && sweep.next == index).then(|| f(sweep))
        })
    }

    /// Send the next place's query, or collect the outstanding one. Called once per game tick.
    fn sweep_tick() {
        let outcome = match sweep_work() {
            Work::Idle => Outcome::Nothing,
            Work::Send {
                generation,
                index,
                block,
            } => {
                let value = crate::lobby_publish::map_value(
                    er_invasion_warp_core::invasion_warp::BlockKey::from_raw(block),
                );
                match send_query(
                    &[(LOBBY_MAP_KEY, value.as_str(), COMPARISON_EQUAL)],
                    RESULT_COUNT,
                ) {
                    Some(call) => {
                        with_this_sweep(generation, index, |sweep| sweep.call = Some(call));
                        Outcome::Nothing
                    }
                    // Steam was not resolvable this tick. The place keeps its turn.
                    None => Outcome::Nothing,
                }
            }
            Work::Poll {
                generation,
                index,
                call,
            } => match poll_query(call) {
                Answer::Pending => Outcome::Nothing,
                // Asked again, never counted as zero.
                Answer::Failed => {
                    with_this_sweep(generation, index, |sweep| sweep.call = None);
                    Outcome::Nothing
                }
                Answer::Count(matching) => with_this_sweep(generation, index, |sweep| {
                    let block = sweep.blocks[index];
                    sweep.call = None;
                    sweep.answered += 1;
                    if matching > 0 {
                        sweep.lobbies = fetch_lobbies(matching);
                        sweep.found = Some(block);
                        sweep.finished = true;
                        return Outcome::Found(block);
                    }
                    sweep.next += 1;
                    if sweep.next >= sweep.blocks.len() {
                        sweep.finished = true;
                        return Outcome::Empty(sweep.answered);
                    }
                    Outcome::Nothing
                })
                .unwrap_or(Outcome::Nothing),
            },
        };
        match outcome {
            Outcome::Nothing => {}
            Outcome::Found(block) => {
                // The queued places will never be asked now.
                crate::local_invasion_filter::search_banner::clear();
                // The idle walk runs during ordinary play, so only a search somebody started may
                // say so on screen; the finding is still kept for `hunt_target`.
                let a_search_asked_for_this = crate::local_invasion_filter::finger_reach()
                    != crate::local_invasion_filter::FINGER_REACH_NONE;
                let notice = crate::local_invasion_filter::current_config_snapshot()
                    .is_none_or(|config| config.reject_notice);
                if a_search_asked_for_this {
                    crate::local_invasion_filter::banner::announce_found_host(notice, block);
                }
                crate::standalone_log(format_args!(
                    "sweep: a host is in {} -- the search points there and stops widening; the \
                     place queue is cleared so the banner names the answer instead of the places \
                     it is no longer asking about.",
                    crate::lobby_publish::map_value(
                        er_invasion_warp_core::invasion_warp::BlockKey::from_raw(block)
                    )
                ));
                report_found_lobbies();
            }
            Outcome::Empty(asked) => {
                crate::standalone_log(format_args!(
                    "sweep: all {asked} nearby place(s) answered zero, so the neighbourhood is \
                     measurably empty. `Both near and far` drops the location filter from here \
                     and the query goes out exactly as Seamless builds it; `Nearby only` keeps \
                     asking, because staying near is what that row is for."
                ));
                // The band ladder does not climb here: this branch is unreachable during a live
                // search (`sweep_tick` runs only while idle; run `br-20260918-015127-6a6f`), so
                // `failed_cycle::climb_band_on_failed_cycle` owns the climb. Only the near-and-far
                // row widens, so only it gets the banner.
                if crate::local_invasion_filter::finger_reach_is_near_and_far() {
                    let notice = crate::local_invasion_filter::current_config_snapshot()
                        .is_none_or(|config| config.reject_notice);
                    // `mod_only` false: no filter of ours goes out from here.
                    crate::local_invasion_filter::banner::announce_search_everywhere(
                        notice, asked, false,
                    );
                }
            }
        }
    }
}
