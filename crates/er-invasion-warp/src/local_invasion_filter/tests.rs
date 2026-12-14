//! Tests for the local invasion filter. Several read the parent's source with `include_str!`, so
//! they live outside it and never find their own assertion text.

use super::*;

/// The filter's source as these tests read it: the parent plus the modules split out of it. Add a
/// module here on the next split. The parent comes last: `product_code` truncates at the first
/// test-configuration attribute, and only the parent has one.
const FILTER_SOURCE: &str = concat!(
    include_str!("join_outcome.rs"),
    include_str!("../local_invasion_filter.rs"),
);

/// Every option that changes behaviour has to show up in the `config loaded` line, so a hot-reload
/// is verifiable. Checked against the struct's real field list.
#[test]
fn every_behaviour_changing_option_is_named_in_the_config_line() {
    let config_source = include_str!("../../../er-invasion-warp-core/src/local_invasion.rs");
    let start = config_source
        .find("pub struct LocalInvasionConfig")
        .expect("the config struct");
    let body = &config_source[start..];
    let end = body.find("\n}").expect("end of the struct");
    let fields: Vec<&str> = body[..end]
        .lines()
        .filter_map(|line| line.trim().strip_prefix("pub "))
        // A field declaration, not the `pub struct ... {` header the scrape starts on: it must
        // carry a type, and its name must be a plain identifier.
        .filter(|rest| rest.contains(':'))
        .filter_map(|rest| rest.split(':').next())
        .map(str::trim)
        .filter(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .collect();
    assert!(
        fields.len() >= 8,
        "field scrape found only {fields:?} -- the struct's shape changed and this test is no \
         longer reading it"
    );

    let source = FILTER_SOURCE;
    let line_start = source
        .find("local-invasion: config loaded")
        .expect("the config-loaded log line");
    // The format string plus its whole argument list, bounded by the call's own closing `));`
    // rather than by a character count -- a fixed window silently truncates the moment a
    // comment is added to the argument list, and then this test starts failing on fields that
    // are in fact present.
    let call_end = source[line_start..]
        .find("));")
        .expect("the log call must be closed");
    // Comments are stripped and the check is for the read itself, not the bare name, so prose in
    // the argument list cannot satisfy it.
    let call: String = source[line_start..line_start + call_end]
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for field in fields {
        // The two keybinds are reported by name rather than by number, so they appear as
        // `key_name(outcome.config.mark_key)` -- still the read, just rendered for a human.
        assert!(
            call.contains(&format!("outcome.config.{field}")),
            "config option `{field}` never reaches the `config loaded` line, so a user who \
             changes it cannot tell from the log whether it took effect"
        );
    }
}

/// The dwell figure exists to be compared against the game's real frame rate; one that rounds
/// to zero on a plausible interval would read as "the task stopped ticking" and send the next
/// reader hunting a hang that never happened.
#[test]
fn a_dwell_at_a_normal_frame_rate_reports_that_frame_rate() {
    // 600 ticks over 10s -- the shape of the measured `0x11` retry dwell at 60fps.
    assert_eq!(implied_fps(600, 10_000), Some(60));
    // The same wall-clock dwell at half the frame rate: Half the ticks. This is the frame-vs-
    // clock discriminator in miniature -- if the retry is a clock, this is what the log shows.
    assert_eq!(implied_fps(300, 10_000), Some(30));
    // The same tick dwell at half the frame rate: twice the wall clock. If the retry is a frame
    // counter, this is what the log shows instead. The two are distinguishable only because
    // both columns are recorded.
    assert_eq!(implied_fps(600, 20_000), Some(30));
}

/// Degenerate intervals must decline to divide rather than emit a misleading number: two
/// transitions inside one tick say nothing about the frame rate.
#[test]
fn an_interval_too_short_to_divide_reports_nothing_rather_than_zero() {
    assert_eq!(implied_fps(0, 10_000), None, "no ticks elapsed");
    assert_eq!(implied_fps(600, 0), None, "no time elapsed");
    assert_eq!(implied_fps(0, 0), None);
}

/// A dwell shorter than a millisecond per tick must not be reported as zero fps -- it is a very
/// fast interval, and zero would read as a stall.
#[test]
fn a_sub_millisecond_dwell_never_reports_as_a_stalled_task() {
    assert_ne!(implied_fps(1, 1), Some(0));
    assert_eq!(implied_fps(1, 1), Some(1000));
}

/// The mark keys are the historical defaults, and distinct from the two function keys.
///
/// Two pollers on one key eat each other's `GetAsyncKeyState` edge. Only the defaults can be
/// asserted; the keys are configurable.
#[test]
fn the_default_mark_keys_are_insert_and_delete_and_are_distinct_from_the_function_keys() {
    let defaults = er_invasion_warp_core::local_invasion::LocalInvasionConfig::default();
    assert_eq!(defaults.mark_key, 0x2d, "VK_INSERT");
    assert_eq!(defaults.unmark_key, 0x2e, "VK_DELETE");
    for function_key in [
        defaults.enable_toggle_key,
        defaults.settings_key,
        defaults.band_census_key,
    ] {
        assert_ne!(defaults.mark_key, function_key);
        assert_ne!(defaults.unmark_key, function_key);
    }
    assert_ne!(defaults.enable_toggle_key, defaults.settings_key);
    assert_ne!(defaults.band_census_key, defaults.enable_toggle_key);
    assert_ne!(defaults.band_census_key, defaults.settings_key);
}

/// A player who names a key must be able to see which key is live, or a typo that parsed into
/// some other valid key is indistinguishable from the feature being broken.
#[test]
fn the_configured_keys_render_names_a_player_would_recognise() {
    let defaults = er_invasion_warp_core::local_invasion::LocalInvasionConfig::default();
    assert_eq!(
        er_invasion_warp_core::keybind::key_name(defaults.mark_key),
        "Insert"
    );
    assert_eq!(
        er_invasion_warp_core::keybind::key_name(defaults.unmark_key),
        "Delete"
    );
}

#[test]
fn this_module_installs_exactly_five_detours_and_all_three_seamless_ones_are_read_only() {
    // The hook budget:
    //   ORIG_SET_JOIN_DATA    -- the game's SetMultiplayJoinData, where matches are judged.
    //   ORIG_SHOW             -- ersc's menu builder, observation only (OSM has no static).
    //   ORIG_BUILD_LOBBY_KEY  -- ersc's lobby-key builder, observation only: the key exists only
    //                            as a stack `std::string` inside one function.
    //   ORIG_INVADE_ACTION    -- ersc's "Invade world" action, observation only: an invasion item
    //                            does not open the menu (run `br-20260908-230004-d163`: 13
    //                            matches, zero OSM captures).
    //   ORIG_JOIN_SESSION     -- the game's CSSessionManager::JoinSession, the one that refuses:
    //                            a one-shot `REFUSE_NEXT_JOIN` latch cut a rejection from ~30s
    //                            (30278ms, 30201ms on br-20260910-012622-fd23) to 25-34ms.
    // The cancel action stays un-hooked: only we call it, with `(OSM, 0, 1, 1)`.
    let source = filter_module_code();
    let orig_slots = source.matches("\nstatic ORIG_").count();
    assert_eq!(orig_slots, 5, "detour budget is five trampolines");
    assert!(source.contains("\nstatic ORIG_SET_JOIN_DATA"));
    assert!(source.contains("\nstatic ORIG_SHOW"));
    assert!(source.contains("\nstatic ORIG_BUILD_LOBBY_KEY"));
    assert!(source.contains("\nstatic ORIG_INVADE_ACTION"));
    assert!(source.contains("\nstatic ORIG_JOIN_SESSION"));
    assert!(
        !source.contains("static ORIG_CANCEL_ACTION"),
        "the cancel action must stay un-hooked -- we are its only caller, so a detour on it \
         would only ever observe ourselves"
    );
    // The three Seamless seams are observers: each one runs the original with its arguments
    // untouched and alters nothing. The invade one is the newest, so it is the one a future
    // edit is most likely to turn into a driver by accident.
    assert!(
        source.contains("unsafe { core::mem::transmute::<usize, ErscActionFn>(orig)(a, b, c, d) }"),
        "the invade observer must pass every argument through unchanged"
    );
}

/// Turning the filter off must not turn the banner off (`reject_notice` governs it): the
/// announcement must come before the `enabled` early return.
#[test]
fn disabling_the_filter_leaves_the_arrival_banner_speaking() {
    let source = filter_module_code();
    let judge = source
        .split_once("fn judge_incoming_match(")
        .expect("judge_incoming_match exists")
        .1;
    let disabled = judge
        .split_once("if !config.enabled {")
        .expect("the disabled arm exists")
        .1;
    let arm = &disabled[..disabled.len().min(600)];
    assert!(
        arm.contains("banner::announce_arrival(config.reject_notice"),
        "a disabled filter must still announce the arrival, gated on reject_notice rather than on \
         enabled"
    );
    // And it must be the arrival wording, not a verdict: nothing was judged, so claiming a
    // rejection or a success there would be a lie about what the mod did.
    for verdict in ["announce_rejection", "announce_success"] {
        assert!(
            !arm.contains(verdict),
            "the disabled arm must not claim a verdict it never reached: {verdict}"
        );
    }
}

/// The lobby-key observer must stay an observer: `lobby_key` is never written, and no filter is
/// ever added on `lobby_key` or `lobby_type`, which decide who can see whom. Separate namespaced
/// keys are allowed (2026-08-06: a lobby lacking a filtered key is excluded, 13 lobbies -> 0).
#[test]
fn the_lobby_key_is_never_published_or_altered() {
    let code = product_code();
    // The keys that decide mutual visibility. Writing or filtering on either changes what other
    // players match, so they stay banned by name rather than by call.
    for reserved in ["lobby_key", "lobby_type"] {
        assert!(
            !code.contains(&format!("\"{reserved}\"")),
            "{reserved}: this key decides who can see whom -- publishing or filtering on it \
             changes what every other Seamless player matches"
        );
    }
    // And the observer calls the original before reading, so a fault in our read can never
    // change the key Seamless publishes.
    // Read through `filter_module_code` rather than from the parent file directly: the observer
    // moved into `lobby_key_observer.rs` on 2026-09-16 and this `expect` then fired against code
    // that had not changed at all.
    let source = filter_module_code();
    let observer = source
        .split("unsafe extern \"system\" fn build_lobby_key_observer")
        .nth(1)
        .expect("the observer exists");
    let body = &observer[..observer.find("\n}\n").unwrap_or(observer.len())];
    let call_at = body.find("ErscActionFn").expect("calls the trampoline");
    let read_at = body
        .find("read_std_string")
        .expect("reads the produced string");
    assert!(
        call_at < read_at,
        "the original must run before the string is read"
    );
}

/// This module's shipping code, with comments (prose names the banned calls) and the test module
/// (ban lists are string literals) removed, stripped per file.
fn product_code() -> String {
    [FILTER_SOURCE, include_str!("actions.rs")]
        .map(|source| {
            let shipping = source
                .split_once("#[cfg(test)]")
                .map_or(source, |(before, _)| before);
            shipping
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .join("\n")
}

/// `product_code` stops at the first `#[cfg(test)]`, so that attribute may only appear last.
///
/// An early one would cut the scanned string short and let absence checks pass (2026-09-15: it
/// truncated the parent to 133 lines). Use `#[allow(unused)]`, a `cfg(test)` submodule, or a module
/// path instead.
#[test]
fn the_only_cfg_test_in_scanned_source_is_the_trailing_test_module() {
    let attribute = format!("#[cfg({})]", "test");
    for (name, source) in [
        ("local_invasion_filter.rs", FILTER_SOURCE),
        ("actions.rs", include_str!("actions.rs")),
    ] {
        let occurrences = source.matches(&attribute).count();
        assert!(
            occurrences <= 1,
            "{name} carries {occurrences} `cfg(test)` attributes; product_code() truncates at the \
             first, so every source scan above it reads a fraction of the file"
        );
        let Some((_, tail)) = source.split_once(&attribute) else {
            // No test module in this file at all, so nothing truncates and nothing to place.
            continue;
        };
        assert!(
            tail.trim_start().starts_with("mod tests;"),
            "{name}'s only `cfg(test)` must sit on the trailing test module, not on an item in \
             the middle of the file"
        );
    }
}

/// The filter's own source plus the submodules split out of it, as one string, so a split does
/// not blind the gates that scan it.
fn filter_module_code() -> String {
    [
        FILTER_SOURCE,
        include_str!("actions.rs"),
        include_str!("menu_object.rs"),
        include_str!("banner.rs"),
        include_str!("menu_seams.rs"),
        include_str!("session_field_trace.rs"),
        // Split out on 2026-09-16 when the parent crossed 3200 lines again, and the cost of
        // forgetting these two lines is exactly what the paragraph above predicted: the detour
        // budget read four trampolines instead of five, and `the_lobby_key_is_never_published_or_
        // altered` fired its `expect("the observer exists")` against correct code.
        include_str!("lobby_key_observer.rs"),
        include_str!("search_banner.rs"),
    ]
    .join("\n")
}

fn session_scan_code() -> String {
    let source = include_str!("session_scan.rs");
    let shipping = source
        .split_once("#[cfg(test)]")
        .map_or(source, |(before, _)| before);
    shipping
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// No invasion target may ever be chosen by who the other player is: filtering may decline, it
/// may never select a person. Every primitive is in the process (2026-08-06: ersc calls
/// `GetLobbyOwner` / `GetLobbyMemberByIndex` on its pick), and it needs nothing from the target,
/// so no consent check is possible. `er_map` passes because a host broadcasts its location only by
/// choice.
#[test]
fn no_invasion_target_is_ever_chosen_by_steam_id() {
    let code = product_code();
    // The primitives that turn a candidate set into a named person. Reading an owner to log it
    // would be equally targetable once the value exists, so the call itself is the line.
    for banned in [
        "GetLobbyOwner",
        "GetLobbyMemberByIndex",
        "GetNumLobbyMembers",
        "GetLobbyByIndex",
    ] {
        assert!(
            !code.contains(&format!("{banned}(")),
            "{banned}: choosing a lobby by who is in it targets a person who never opted in -- \
             filtering may decline, it may never select a person"
        );
    }
    // And no allowlist of accounts, however it is spelled.
    for banned in [
        "steam_id_allow",
        "steamid_allow",
        "target_steam_id",
        "friend_steam_id",
    ] {
        assert!(
            !code.contains(banned),
            "{banned}: an account allowlist is person-targeting with extra steps"
        );
    }
}

/// The watched window must actually cover the fields the static read identified, or a VM write
/// to one of them is invisible and the whole point of the tracing is lost.
#[test]
fn the_session_watch_window_covers_every_known_field() {
    let begin = session_field_trace::SESSION_WATCH_BEGIN;
    let end = begin + session_field_trace::SESSION_WATCH_WORDS * 8;
    // Every build's state field, not just the installed one's: the window is a compile-time
    // constant and the same code traces whichever build is loaded, so a window that covers
    // a stale build's state offset but not the supported one's would trace nothing at all.
    for abi in ersc::SUPPORTED {
        assert!(
            abi.session_state_offset >= begin && abi.session_state_offset < end,
            "{}'s state field at {:#x} is outside the watched window {begin:#x}..{end:#x}",
            abi.version,
            abi.session_state_offset,
        );
        assert!(
            abi.session_guard_offset >= begin && abi.session_guard_offset < end,
            "{}'s guard field at {:#x} is outside the watched window {begin:#x}..{end:#x}",
            abi.version,
            abi.session_guard_offset,
        );
    }
    for (name, offset) in [
        ("lobby id", 0x178),
        ("lobby owner", 0x180),
        ("offer block start", 0x190),
        ("seek flag", 0x1d4),
        ("seek latch", 0x1f0),
        ("offer block end", 0x220),
        ("lobby-key flag byte", 0x229),
    ] {
        assert!(
            offset >= begin && offset < end,
            "{name} at {offset:#x} is outside the watched window {begin:#x}..{end:#x}"
        );
    }
}

/// The window is read every frame, so it must stay small enough to be free.
#[test]
fn the_session_watch_window_stays_small() {
    const {
        assert!(
            session_field_trace::SESSION_WATCH_WORDS * 8 <= 0x200,
            "a per-frame read of this size is no longer negligible"
        )
    };
}

/// The digest is SHA-256 hex. A probe that expected the 16-character `%016llX` intermediate
/// would print a truncation of the wrong string and answer "did the key change" with noise --
/// which is the one question this probe exists to answer.
#[test]
fn the_lobby_key_is_a_sha256_hex_digest_not_the_sixteen_char_intermediate() {
    assert_eq!(ersc::LOBBY_KEY_HEX_LEN, 64);
    assert_ne!(ersc::LOBBY_KEY_HEX_LEN, 16);
}

/// `mov dword ptr [rdi + displacement], immediate` -- `C7 /0` with a disp32 on `rdi`.
///
/// How a test asks whether a pin encodes the offset and code its [`ersc::Abi`] claims.
fn mov_dword_rdi(displacement: usize, immediate: u32) -> Vec<u8> {
    let mut bytes = vec![0xc7, 0x87];
    bytes.extend_from_slice(&(displacement as u32).to_le_bytes());
    bytes.extend_from_slice(&immediate.to_le_bytes());
    bytes
}

/// `cmp dword ptr [rdi + displacement], imm8` -- `83 /7`, the form both builds use for the
/// small idle sentinel.
fn cmp_dword_rdi_imm8(displacement: usize, immediate: u8) -> Vec<u8> {
    let mut bytes = vec![0x83, 0xbf];
    bytes.extend_from_slice(&(displacement as u32).to_le_bytes());
    bytes.push(immediate);
    bytes
}

/// `cmp dword ptr [rdi + displacement], imm32` -- `81 /7`, used for the guard poison value,
/// which does not fit an imm8.
fn cmp_dword_rdi_imm32(displacement: usize, immediate: u32) -> Vec<u8> {
    let mut bytes = vec![0x81, 0xbf];
    bytes.extend_from_slice(&(displacement as u32).to_le_bytes());
    bytes.extend_from_slice(&immediate.to_le_bytes());
    bytes
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Every declared offset and state code must appear, encoded, inside the pin it describes.
///
/// The pins are generated and verified by `build.rs`, so a hand-edited offset or code fails here.
#[test]
fn every_abi_number_is_encoded_in_the_bytes_that_were_measured_for_it() {
    for abi in ersc::SUPPORTED {
        let invade = abi.invade_prologue;
        let cancel = abi.cancel_prologue;
        assert!(
            contains(
                invade,
                &mov_dword_rdi(abi.session_state_offset, abi.state_searching)
            ),
            "{}: the invade pin does not write {:#x} to S+{:#x}",
            abi.version,
            abi.state_searching,
            abi.session_state_offset,
        );
        assert!(
            contains(
                cancel,
                &mov_dword_rdi(abi.session_state_offset, abi.state_cancelling)
            ),
            "{}: the cancel pin does not write {:#x} to S+{:#x}",
            abi.version,
            abi.state_cancelling,
            abi.session_state_offset,
        );
        assert!(
            contains(
                invade,
                &cmp_dword_rdi_imm8(abi.session_state_offset, abi.state_idle as u8)
            ),
            "{}: the invade pin does not gate on S+{:#x} == {:#x}",
            abi.version,
            abi.session_state_offset,
            abi.state_idle,
        );
        for (name, pin) in [("invade", invade), ("cancel", cancel)] {
            assert!(
                contains(
                    pin,
                    &cmp_dword_rdi_imm32(abi.session_guard_offset, ersc::SESSION_GUARD_POISON)
                ),
                "{}: the {name} pin does not check the guard at S+{:#x}",
                abi.version,
                abi.session_guard_offset,
            );
        }
    }
}

/// One row of [`the_pinned_abis_are_the_ones_measured_out_of_the_two_seamless_builds`], named
/// rather than left as a four-element tuple so the numbers say which is which.
struct Measured {
    version: &'static str,
    /// `show`, invade action, cancel action, `BuildLobbyKey`.
    rvas: [usize; 4],
    /// Session state, session guard.
    fields: [usize; 2],
    /// Idle, searching, cancelling, offer-received.
    states: [u32; 4],
}

/// The exact addresses and numbers, so a change to any of them is a deliberate edit to a test
/// that says where its value came from -- not a silent drift.
#[test]
fn the_pinned_abi_is_the_one_measured_out_of_the_supported_seamless_build() {
    // The supported build, measured in place -- see this module's `ersc` docs for what
    // identifies each address; none was taken from a byte match alone. There is one build here
    // and there is never more than one: a build that is no longer latest leaves nothing behind.
    let expected = [Measured {
        version: "2.0.3",
        rvas: [0x2_41c0, 0x2_5870, 0x2_58f0, 0xb_0180],
        fields: [0x150, 0x14c],
        states: [0x01, 0x0e, 0x23, 0x13],
    }];
    assert_eq!(ersc::SUPPORTED.len(), expected.len());
    for (
        abi,
        Measured {
            version,
            rvas,
            fields,
            states,
        },
    ) in ersc::SUPPORTED.iter().zip(&expected)
    {
        assert_eq!(&abi.version, version);
        assert_eq!(
            [
                abi.show_rva,
                abi.invade_action_rva,
                abi.cancel_action_rva,
                abi.build_lobby_key_rva
            ],
            *rvas,
            "{version} addresses"
        );
        assert_eq!(
            [abi.session_state_offset, abi.session_guard_offset],
            *fields,
            "{version} session fields"
        );
        assert_eq!(
            [
                abi.state_idle,
                abi.state_searching,
                abi.state_cancelling,
                abi.state_offer_received
            ],
            *states,
            "{version} state codes"
        );
    }
}

/// Each pin has to identify a function rather than a code shape.
///
/// Five option actions share their first fourteen bytes, so a pin must reach past them.
#[test]
fn the_version_discriminator_actually_discriminates() {
    const SHARED_OPTION_ACTION_OPENING: usize = 14;
    for abi in ersc::SUPPORTED {
        assert!(
            abi.invade_prologue.len() > SHARED_OPTION_ACTION_OPENING * 3,
            "{}: a pin that stops near the shared opening identifies a code shape, not a function",
            abi.version
        );
        // Within one build the four entry points must be four different addresses.
        let mut rvas = [
            abi.show_rva,
            abi.invade_action_rva,
            abi.cancel_action_rva,
            abi.build_lobby_key_rva,
        ];
        rvas.sort_unstable();
        let unique = rvas.windows(2).all(|pair| pair[0] != pair[1]);
        assert!(unique, "{}: two entry points share an address", abi.version);
        // And invade must be distinguishable from cancel, which the old fourteen-byte pins
        // were not -- they were byte-identical.
        assert_ne!(
            abi.invade_prologue, abi.cancel_prologue,
            "{}: invade and cancel must not share a pin",
            abi.version
        );
    }
}

/// The refusal is fail-closed and says which builds it knows, so an unrecognised Seamless
/// produces an actionable line rather than a filter that silently does nothing.
#[test]
fn an_unrecognised_seamless_build_is_refused_rather_than_guessed_at() {
    let source = FILTER_SOURCE;
    let resolver = source
        .split_once("fn resolve_ersc_abi(")
        .expect("the version gate exists")
        .1
        .split_once("\n}")
        .expect("gate body")
        .0;
    // Exactly one match. Zero is an unknown build; two would mean the discriminator does not
    // discriminate. Both refuse.
    assert!(
        resolver.contains("ambiguous"),
        "a build matching two ABIs must be refused, not resolved to whichever came first"
    );
    assert!(
        resolver.contains("ABI_REFUSED"),
        "the refusal has to be remembered, or it is re-reported every tick"
    );
    assert!(
        resolver.contains("invade_prologue"),
        "the discriminator must be the invade action -- `show` is byte-identical between the \
         builds AND is hooked by this module"
    );
    assert!(
        !resolver.contains("show_prologue"),
        "`show` cannot discriminate: it is the same code at a different address in both builds"
    );
    // Every refusal path has to leave the caller with nothing to call.
    assert!(
        resolver.contains("None"),
        "an unrecognised build must yield no ABI at all"
    );
}

#[test]
fn capturing_the_menu_object_is_not_gated_on_the_seamless_tag() {
    // 2026-08-05: gating OSM on the `+0x68` `seamless` tag never matched (`REJECT ...` then
    // `cannot cancel -- session is not resolvable`). The tag is diagnostic only.
    let source = filter_module_code();
    // Both observers hand their pointer to the same helper, so the gate could only reappear
    // there. Checking the helper covers `show` and the invade action at once.
    let observer = source
        .as_str()
        .split_once("fn capture_osm(")
        .expect("capture_osm exists")
        .1
        .split_once("\n}")
        .expect("helper body")
        .0;
    assert!(
        observer.contains("OSM.swap(osm,"),
        "the helper must store the pointer it was handed"
    );
    // The tag is still read, once, as a diagnostic in the log line that follows the store -- so
    // the property to assert is order, not absence. Nothing before the store may consult it.
    let before_store = observer
        .split_once("OSM.swap(osm,")
        .expect("the store is in the helper")
        .0;
    assert!(
        !before_store.contains("osm_tag_matches"),
        "storing OSM must not be conditional on the tag"
    );
    // And the resolver must validate the shape it actually depends on instead.
    let resolver = source
        .split_once("fn resolve_session(")
        .expect("resolve_session exists")
        .1
        .split_once("\n}")
        .expect("resolver body")
        .0;
    assert!(
        !resolver.contains("osm_tag_matches"),
        "no tag gate in the resolver either"
    );
    assert!(
        resolver.contains("read_session_state"),
        "validate the state field instead"
    );
}

#[test]
fn self_recovery_cannot_resume_a_search_after_a_kept_match() {
    // A successful invasion unwinds through the same states as a failed one (2026-08-06: `KEEP`
    // then `0x15 -> 0x22 -> 0x23 -> 0x00 IDLE`), so `Verdict::Keep` must disarm the restart loop.
    let source = filter_module_code();
    let recovery = source
        .split_once("fn arm_self_recovery(")
        .expect("self-recovery exists")
        .1
        .split_once("\n}")
        .expect("self-recovery body")
        .0;
    assert!(
        recovery.contains("AUTO_SEARCH_ARMED"),
        "self-recovery must consult the armed flag -- it is the ONLY thing distinguishing a \
         dead attempt from a successful invasion, both of which sit at idle"
    );
    let armed_at = recovery.find("AUTO_SEARCH_ARMED").expect("checked above");
    let invade_at = recovery.find("rearm_reinvade(");
    assert!(
        invade_at.is_some_and(|at| armed_at < at),
        "the armed check must come BEFORE arming a restart, or a kept match restarts once \
         before the guard is consulted"
    );
    // And the disarm on an accepted match is the other half of the same invariant.
    //
    // It used to live in a `Keep` arm beside a `Reject` arm. The location filter was deleted on
    // 2026-09-15, so there is one path now and every match takes it -- which makes the disarm
    // more load-bearing, not less: there is no longer a second arm that could have done it.
    let accept = source
        .split_once("fn judge_incoming_match(")
        .expect("the join-data handler exists")
        .1;
    assert!(
        accept[..accept.find("\nfn ").unwrap_or(accept.len())]
            .contains("AUTO_SEARCH_ARMED.store(false"),
        "an accepted match must disarm the loop; self-recovery relies on it"
    );
}

#[test]
fn the_stall_detector_never_times_the_searching_state() {
    // Searching means "nobody has matched yet" and is unbounded by nature -- three consecutive
    // live queries on 2026-08-06 returned 0, 0 and 1 lobbies. Timing it would cancel a healthy
    // search in a quiet bracket, which is the single most obvious way to get a stall detector
    // wrong. The rule lives in `stall_watchdog::is_transient`; this pins that the caller does
    // not reintroduce a timer of its own alongside it.
    let source = filter_module_code();
    let watcher = source
        .split_once("fn watch_for_stall(")
        .expect("stall watcher exists")
        .1
        .split_once("\n}")
        .expect("watcher body")
        .0;
    assert!(
        !watcher.contains("SESSION_STATE_SEARCHING"),
        "the watcher must not special-case SEARCHING -- the detector decides what is timed, \
         and it deliberately never times a state that is unbounded by nature"
    );
    assert!(
        watcher.contains("observe("),
        "the watcher feeds the detector rather than deciding staleness itself"
    );
    // The regression this pins, 2026-08-06: the watchdog cancelled a match it had just kept,
    // five seconds after accepting it, because the session dwells in 0x15 while loading into
    // the host's world. No choice of timed states fixes that -- a successful join walks 0x22
    // and 0x23 exactly like a cancel does -- so the arming gate is the whole defence.
    let armed_at = watcher
        .find("AUTO_SEARCH_ARMED")
        .expect("the watcher must only run while the hunt is armed");
    let observe_at = watcher.find("observe(").expect("checked above");
    assert!(
        armed_at < observe_at,
        "the armed check must come BEFORE any observation, or a kept match is timed as a \
         stalled handshake and the invasion is cancelled out from under the player"
    );
}

#[test]
fn the_auto_search_arms_on_the_invade_transition_not_on_merely_being_busy() {
    // Arming keys on the transition into searching, not "not idle" (2026-08-05: a stand-down
    // re-armed a frame later); the store scan found `S+0x110 = 0x0d` at exactly one site.
    let source = filter_module_code();
    // Assembled, not written out: a test that scans its own file finds its own assertion text.
    // That has now bitten twice in this module, so every needle here is built at runtime.
    assert!(
        !source.contains(&format!("fn observe_{}", "user_search")),
        "the not-idle heuristic must stay gone, not sit alongside the replacement"
    );
    let tracer = source
        .split_once("fn trace_session_state(")
        .expect("tracer exists")
        .1
        .split_once("\n}")
        .expect("tracer body")
        .0;
    assert!(
        tracer.contains("state_searching") && tracer.contains("AUTO_SEARCH_ARMED"),
        "arming belongs on the SEARCHING transition"
    );
    assert!(
        !tracer.contains("!= abi.state_idle") && !tracer.contains("!= session.abi.state_idle"),
        "not-idle must never again stand in for a search having been started"
    );
    // Our own restart writes the same value the option does, so it has to be claimed first or
    // the tracer credits the user for it.
    assert!(source.contains("fn note_state_after_our_action"));
    let reinvade = source
        .split_once("fn drive_pending_reinvade(")
        .expect("re-invade exists")
        .1
        .split_once("\n}")
        .expect("re-invade body")
        .0;
    assert!(
        reinvade.contains("note_state_after_our_action"),
        "an unclaimed restart is indistinguishable from the user pressing Invade world"
    );
}

/// The recovery loop must not re-arm against an invade action it cannot call.
///
/// 6056 (2026-09-08) and 7523 (2026-09-09) `rearmed=0` restart lines came from `ersc_action`
/// returning `None` silently inside `drive_pending_reinvade`; the probe sits at the arming
/// decision and reports once per change.
#[test]
fn the_recovery_loop_probes_the_invade_action_before_re_arming() {
    let source = filter_module_code();
    let recovery = source
        .split_once("fn arm_self_recovery(")
        .expect("self-recovery exists")
        .1
        .split_once("\n}")
        .expect("self-recovery body")
        .0;
    let probe = recovery
        .find("invade_action_callable")
        .expect("the re-arm is gated on the action being callable");
    let arm = recovery
        .find("rearm_reinvade(")
        .expect("the re-arm sets the pending flag");
    assert!(
        probe < arm,
        "the probe must come BEFORE the arming, or the tick that learns the action is uncallable \
         has already queued a restart that nothing can consume"
    );
    let callable = source
        .split_once("fn invade_action_callable(")
        .expect("the probe exists")
        .1
        .split_once("\n}\n")
        .expect("probe body")
        .0;
    assert!(
        callable.matches("INVADE_ACTION_UNCALLABLE.swap(").count() == 2,
        "the latch must report BOTH directions with a swap -- a load-then-store would log every \
         tick, and a one-way latch leaves a recovered session looking dead"
    );
    assert!(
        callable.contains("inside_ersc_callback"),
        "a thread inside an ersc callback is a temporary refusal, not a broken build; latching on \
         it would stand the hunt down for the session over one badly-timed tick"
    );
}

#[test]
fn starting_or_ending_an_invasion_attempt_invalidates_the_pin_cache() {
    // `restyle_live_pins` early-returns on an unchanged signature, so the attempt state must be in
    // it for the dim to reach an open map. The process-global latch is restored afterwards.
    let restore = er_invasion_warp_core::warp::invasion_attempt_in_flight();
    er_invasion_warp_core::warp::set_invasion_attempt_in_flight(false);
    let idle = pin_choice_signature();
    er_invasion_warp_core::warp::set_invasion_attempt_in_flight(true);
    let searching = pin_choice_signature();
    er_invasion_warp_core::warp::set_invasion_attempt_in_flight(false);
    let idle_again = pin_choice_signature();
    er_invasion_warp_core::warp::set_invasion_attempt_in_flight(restore);
    assert_ne!(
        idle, searching,
        "an attempt starting must invalidate the pin cache or the live map never dims"
    );
    assert_eq!(
        idle, idle_again,
        "and it must go back, or the map would never un-dim"
    );
}

#[test]
fn nothing_writes_one_icon_id_across_every_param_row() {
    // Regression, 2026-08-05, caught live. The map's param rows are built with a per-location
    // icon and were then re-stamped with a single id over every row, so the tiers were
    // computed correctly (`chosen=3` then `chosen=96` in the log as marks were added) and then
    // flattened before anything rendered. Every write of the icon field must come from the
    // per-appearance helper.
    let source = include_str!("../map_hooks.rs");
    assert!(
        source.contains("invasion_pin_icon_id_for("),
        "the map must choose icons per location"
    );
    // Anchored on a string unique to the re-stamp. `PARAM_ICON_ID_OFFSET;` is not: an earlier
    // `use` of the same constant matched first and put the window over unrelated code.
    let restamp = source
        .split_once("let stamp_signature")
        .expect("re-stamp block")
        .1;
    let restamp = &restamp[..restamp.len().min(2_000)];
    assert!(
        !restamp.contains(&format!("invasion_pin_icon_id{}", "(")),
        "the re-stamp must not use the single-icon helper -- that is what flattened the tiers"
    );
    assert!(
        restamp.contains("for (index, row) in rows.iter_mut().enumerate()"),
        "the re-stamp has to be per row, with the index that identifies the location"
    );
}

#[test]
fn the_recurring_build_fingerprint_never_reads_a_function_this_module_hooks() {
    // 2026-08-05: fingerprinting `show`'s bytes measured our own detour (`ErscUnrecognised`). The
    // recurring check must read something nothing patches.
    let source = FILTER_SOURCE;
    let resolver = source
        .split_once("fn resolve_session(")
        .expect("resolve_session exists")
        .1
        .split_once("\n}")
        .expect("resolver body")
        .0;
    // No prologue at all. The fingerprint moved off code entirely on 2026-09-08 after being
    // broken a third time: `show` (our detour, 2026-08-05), then `invade` (our detour), then
    // `cancel` (a Frida Interceptor attached beside us for twenty minutes), each time reading a
    // trampoline and reporting `ErscUnrecognised` on a live rejection. Any function may be hooked
    // by anyone, so naming a currently-unhooked one just schedules the next occurrence.
    for prologue in ["show_prologue", "invade_prologue", "cancel_prologue"] {
        assert!(
            !resolver.contains(prologue),
            "the recurring fingerprint must not read {prologue} -- any function's bytes can be \
             replaced by a hook, ours or someone else's"
        );
    }
    assert!(
        resolver.contains("module_identity_holds("),
        "fingerprint the mapped file rather than the state of its code"
    );
    // And that check must read the PE header rather than reaching back to a prologue.
    let identity = source
        .split_once("fn module_identity_holds(")
        .expect("module_identity_holds exists")
        .1;
    let identity = &identity[..identity.len().min(2_000)];
    assert!(
        identity.contains("er_game_base::pe::header_fields(")
            && identity.contains(".timestamp")
            && identity.contains(".size_of_image"),
        "the identity must come from PE-header fields, which no hook rewrites"
    );
    assert!(
        !identity.contains("_prologue"),
        "the identity check must not fall back to reading code"
    );
}

#[test]
fn the_ersc_action_prologues_are_the_bytes_read_out_of_the_shipped_dlls() {
    // Read from the shipped Seamless DLL in place. If these ever need changing, re-read the
    // DLL; do not adjust them to make a hook install.
    for abi in ersc::SUPPORTED {
        for (name, pin) in [
            ("invade", abi.invade_prologue),
            ("cancel", abi.cancel_prologue),
        ] {
            assert_eq!(
                &pin[..4],
                &[0xf3, 0x0f, 0x1e, 0xfa],
                "{}: the {name} action opens with endbr64",
                abi.version
            );
        }
        // The two functions this module does not call open with the eight callee-saved pushes
        // instead, so a pin swapped between the two groups fails here rather than at runtime.
        for (name, pin) in [
            ("show", abi.show_prologue),
            ("lobby-key builder", abi.build_lobby_key_prologue),
        ] {
            assert_ne!(
                &pin[..4],
                &[0xf3, 0x0f, 0x1e, 0xfa],
                "{}: {name} has no endbr64",
                abi.version
            );
            assert_eq!(
                &pin[..2],
                &[0x55, 0x41],
                "{}: {name} pushes rbp, r15",
                abi.version
            );
        }
    }
}

/// The address that broke the filter must not be accepted as a session, and the one that is a real
/// session must still be.
///
/// Run `br-20260906-212236-d9b7` resolved `0x3dfadb`, a three-byte-misaligned window into a table
/// of Wine pointers whose `+0x150` read `01 00 00 00` (`state_idle`) permanently: four rejections,
/// none cancelled. `0x1801b2560` is a real session resolved on this machine.
#[test]
fn the_measured_false_positive_is_not_a_plausible_session_pointer() {
    assert!(
        !plausible_session_pointer(0x3d_fadb),
        "0x3dfadb is not 8-aligned, so it cannot be an object carrying a mutex and pointers -- \
         accepting it cost a live run every cancellation it should have made"
    );
    assert!(
        plausible_session_pointer(0x1_801b_2560),
        "the session this module really resolved must still pass, or the gate has replaced a false \
         positive with a false negative"
    );
    // The null page and the low reservations, which no allocation reaches.
    assert!(!plausible_session_pointer(0));
    assert!(!plausible_session_pointer(0x150));
    // Aligned but too low is still refused; the alignment check is not the only one.
    assert!(!plausible_session_pointer(0x8000));
    // Every misalignment is refused, not merely the one that was measured.
    for offset in 1..8usize {
        assert!(
            !plausible_session_pointer(0x1_801b_2560 + offset),
            "a session pointer off by {offset} byte(s) is not a session pointer"
        );
    }
}

/// The identity check must consult the pointer before it consults the field.
///
/// Three false positives were matched on the `+0x150` value alone; the third came from an address
/// that could not hold an object.
#[test]
fn the_session_identity_check_rejects_implausible_pointers_first() {
    let code = product_code();
    let body = code
        .split_once("fn identifies_a_session(")
        .expect("identifies_a_session must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("plausible_session_pointer("),
        "identifies_a_session must gate on the pointer as well as the state field, or a misaligned \
         fragment of unrelated memory reading 0x01 is a session again"
    );
}

/// The identity check must ask for the session's mutex, not just its state field.
///
/// br-20260908-193258-27ba latched `0x860f90f8`, whose `_Type` at `session+0x100` only the drive
/// refused, so the rejected invasion proceeded.
#[test]
fn the_session_identity_check_requires_a_mutex_where_a_session_carries_one() {
    let code = product_code();
    let body = code
        .split_once("fn identifies_a_session(")
        .expect("identifies_a_session must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("mutex_shape_identifies_a_session("),
        "identifies_a_session must require an _Mtx_internal_imp_t at session+0x100 -- four small \
         integers at known offsets is a signature the scan has already false-positived on four \
         times, and the mutex is the check that caught the fourth one after the fact"
    );
}

/// Judging a match must not throw away the session that would cancel it.
///
/// br-20260908-212740-ea7c cancelled once (`0x0e -> 0x23` via a synthesized owner), then the next
/// `reject 0x3c2b1f00 (WrongBlock)` reported `MenuNeverOpened`: `judge_incoming_match` had
/// invalidated the cached session (already revalidated on every read) just before judging.
#[test]
fn judging_a_match_keeps_the_session_it_will_need_to_cancel_with() {
    let code = product_code();
    let body = code
        .split_once("fn judge_incoming_match(")
        .expect("judge_incoming_match must exist")
        .1;
    let body = body.split_once("\nfn ").expect("a function body").0;
    assert!(
        !body.contains("invalidate_cached_session("),
        "judge_incoming_match must not clear the cached session -- the rejection it is about to \
         make is the one thing that session exists to enforce, and the sweeper takes seconds to \
         find another while the join takes ten"
    );
}

/// The join-in-flight idle refusal is a discovery rule and must not be applied to retention.
///
/// It shrinks discovery's haystack, but applied to the held pointer it refused the session mid-join
/// (br-20260908-212740-ea7c), so `discovering` gates it.
#[test]
fn the_idle_refusal_applies_only_while_choosing_a_new_candidate() {
    let code = product_code();
    let body = code
        .split_once("fn identifies_a_session(")
        .expect("identifies_a_session must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("if discovering && JOIN_IN_FLIGHT.load("),
        "the idle refusal must be gated on `discovering`, or revalidating the cached session \
         fails for exactly as long as a match is in flight"
    );
    let scan = session_scan_code();
    assert!(
        scan.contains("identifies_a_session(abi, session, false)"),
        "cached_scan_for_session revalidates an answer it already holds, so it must ask the \
         retention question, not the discovery one"
    );
    assert!(
        scan.contains("identifies_a_session(abi, candidate, true)"),
        "the sweep is choosing between candidates, so it must ask the discovery question"
    );
}

/// A session that has reached `state_in_world` must still resolve, and must still not be
/// discoverable.
///
/// Without retention, `resolve_session` fails once a join completes, `invasion_attempt_in_flight`
/// is never set, and warping goes live mid-invasion. Without the discovery refusal the scan widens
/// its net (six candidates already latched on a small constant).
#[test]
fn being_in_an_invasion_is_retained_but_never_discovered() {
    let code = product_code();
    let body = code
        .split_once("fn identifies_a_session(")
        .expect("identifies_a_session must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("!discovering && state == abi.state_in_world"),
        "a session already in hand must keep resolving after the join completes, or the warp \
         refusal silently lifts mid-invasion"
    );
    assert!(
        !body.contains("|| state == abi.state_in_world\n"),
        "state_in_world must never join the unconditional accepted set -- that is the discovery \
         question, and it widens a haystack that has already produced six false positives"
    );
    assert!(
        include_str!("ersc.rs").contains("state_in_world: 0x16,"),
        "the state must be named on the ABI table rather than written as a bare literal at the \
         use site, so the next Seamless renumber has one place to re-measure"
    );
}

/// The first reading of a session must not arm the auto-search loop.
///
/// br-20260908-212740-ea7c's first read was `0x0e SEARCHING`, taken as a transition, so the hunt
/// armed before any item use. `LAST_SESSION_STATE` starts at the `usize::MAX` sentinel.
#[test]
fn the_first_reading_of_a_session_is_a_baseline_not_a_search_the_player_started() {
    let code = product_code();
    let body = code
        .split_once("fn trace_session_state(")
        .expect("trace_session_state must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("previous != usize::MAX"),
        "arming the hunt must require a real transition -- armed off a first reading, the stall \
         watchdog cancels a search the player never started and parks the session outside the \
         states ERSC will cancel from"
    );
}

/// The scan's mutex signature must reject a bare `_Mtx_plain`.
///
/// `_Mtx_plain` is `1`. Run br-20260908-200726-15d4 reached `ersc+0x62c908` and accepted
/// `0x451200`, a stride-`0x50` table of `01 00 00 00 00 00 00 00` (`_Count` `0x6fff`).
#[test]
fn the_scans_mutex_signature_rejects_a_bare_plain_type() {
    let code = include_str!("lock_report.rs");
    let body = code
        .split_once("fn mutex_shape_identifies_a_session(")
        .expect("the scan's mutex signature must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("(kind & MTX_TRY) == 0"),
        "the scan's signature must require the _Mtx_try bit MSVC's std::mutex constructor writes; \
         accepting _Mtx_plain accepts the literal value 1, which is what a stride-0x50 table of \
         ones already defeated once"
    );
    assert!(
        body.contains("MTX_COUNT_OFFSET"),
        "the signature must also read _Count -- a non-recursive std::mutex only goes 0 -> 1, and \
         the object that defeated the previous version read 0x6fff there"
    );
}

/// The scan's budget has to cross the module it is scanning.
///
/// Seamless v2.0.1's writable sections total `0xafa0a5` = 10.98 MB (`ERSC` alone 10.94 MB); a
/// `1 << 18`-qword budget crossed 18.2% and stopped silently.
#[test]
fn the_session_scan_budget_covers_all_of_seamlesss_writable_data() {
    /// `0xafa0a5`, rounded up: what ersc.dll v2.0.1's writable sections actually total.
    const ERSC_WRITABLE_BYTES: usize = 11 * 1024 * 1024;
    let covered = super::session_scan::SESSION_SCAN_QWORD_BUDGET * 8;
    assert!(
        covered >= ERSC_WRITABLE_BYTES,
        "the scan budget covers {covered} bytes but ersc.dll has {ERSC_WRITABLE_BYTES} bytes of \
         writable sections, so the scan would stop short and report the miss as an absence"
    );
}

/// A missing OSM must no longer refuse the action.
///
/// Both driven actions (0x64 and 0x75 bytes, ersc.dll v2.0.1, `scripts/disas-ersc.py --whole`)
/// read `rcx` exactly once:
///
/// ```text
/// cancel ersc+0x258d0:  mov rdi, [rcx + 0x58]   then everything via rdi
/// invade ersc+0x25850:  mov rdi, [rcx + 0x58]   then everything via rdi
/// ```
///
/// So `synthesized_owner`, a box we own with the session at `+0x58`, serves; a null OSM produces a
/// shim, never a refusal.
#[test]
fn a_missing_osm_is_answered_with_a_synthesized_owner_rather_than_a_refusal() {
    let code = product_code();
    let body = code
        .split_once("fn ersc_owner_or_refuse(")
        .expect("the owner gate must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("synthesized_owner(session.session)"),
        "a session with no OSM must be driven through a synthesized owner -- the actions read rcx \
         only at +0x58, so Seamless's own object was never required"
    );
    let shim = code
        .split_once("fn synthesized_owner(")
        .expect("the shim must exist")
        .1;
    let shim = shim.split_once("\n}").expect("a function body").0;
    assert!(
        shim.contains("ersc::NEXT_OBJECT_OFFSET"),
        "the shim must write the session at the offset the actions read, derived from the ABI \
         rather than spelled again"
    );
    assert!(
        shim.contains("Ordering::Acquire"),
        "the allocation must be published once and shared, not remade per call"
    );
}

/// The game thread must never sweep.
///
/// Run br-20260908-204210-6513: a 3.5-second stall every 11 seconds (gaps in
/// `er-telemetry-timeseries.jsonl`, median spacing 218 ms; the frame-delta oracle saturates at
/// 50.0 ms). `identifies_a_session` reads heap pointers per candidate, hundreds of thousands of
/// round trips over 1.4 million qwords.
#[test]
fn the_game_thread_reads_the_cache_and_never_sweeps() {
    let code = session_scan_code();
    let body = code
        // The name only. Anchoring on `(base: usize` broke the moment rustfmt wrapped the
        // signature across lines, and a source-scanning test that cannot find its subject reports
        // a fail against code that is correct.
        .split_once("fn cached_scan_for_session(")
        .expect("the windows cached_scan_for_session must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        !body.contains("scan_for_session(base, abi)"),
        "the game-thread entry point must not call the sweep -- it stalled the game task for 3.5s \
         every 11s. It may only validate the cache and ask the worker for another pass"
    );
    assert!(
        body.contains("request_sweep("),
        "it must still ask for a sweep, or a session that appears later is never found"
    );
}

/// A session found without an owner is provisional, and the sweeper keeps looking.
///
/// `owner == 0` is the shape that lets the filter judge and log while `ersc_owner_or_refuse`
/// declines every cancel -- the state every live run has ended
/// in so far. Settling for it permanently would stop the search that is meant to end it.
#[test]
fn a_session_found_without_an_owner_keeps_the_sweeper_looking() {
    let code = session_scan_code();
    let body = code
        // The name only. Anchoring on `(base: usize` broke the moment rustfmt wrapped the
        // signature across lines, and a source-scanning test that cannot find its subject reports
        // a fail against code that is correct.
        .split_once("fn cached_scan_for_session(")
        .expect("the windows cached_scan_for_session must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("owner == 0"),
        "a cached session with no owner must still request a sweep, or the bare answer becomes \
         permanent and the owner is never looked for again"
    );
}

/// The sweeper is bounded, and blocks between passes.
///
/// Every pass ends in a condvar wait (`scripts/check-no-timeouts.py` forbids sleeps), woken by the
/// two callers that want an answer, and the loop stops.
#[test]
fn the_sweeper_is_bounded_and_paces_itself() {
    let code = session_scan_code();
    let body = code
        .split_once("fn sweep_until_answered(")
        .expect("the sweeper must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        body.contains("SESSION_SCAN_MAX_SWEEPS"),
        "the sweeper loop must be bounded"
    );
    assert!(
        body.contains("await_sweep_request(&mut seen, Pacing::AtMostOnePassPerInterval)"),
        "a pass that found nothing must block until the next request, capped by the interval, \
         rather than spinning a core"
    );
    assert!(
        body.contains("await_sweep_request(&mut seen, Pacing::UntilRequested)"),
        "with no passes owed the sweeper must park on a request, not wake on a timer to re-read a \
         budget nothing has touched"
    );
    assert!(
        !body.contains("thread::sleep"),
        "the sweeper must not sleep -- readiness here is the request, and the interval is only its \
         cap"
    );
    const {
        assert!(
            super::session_scan::SESSION_SCAN_MAX_SWEEPS <= 16,
            "the cap has to be small enough that the worst case is a handful of passes, not a habit"
        );
    }
}

/// Every refill of the sweep budget must also wake the sweeper.
///
/// The budget and the wake-up are two halves of one event. A refill that does not raise a request
/// leaves the sweeper parked in `await_sweep_request` with passes owed and nothing coming to end
/// the wait -- which is worse than the sleep this replaced, because that at least woke on its own.
#[test]
fn refilling_the_sweep_budget_always_wakes_the_sweeper() {
    let code = session_scan_code();
    for owner in ["fn invalidate_cached_session(", "fn request_sweep_now("] {
        let body = code.split_once(owner).expect("the refill must exist").1;
        let body = body.split_once("\n}").expect("a function body").0;
        assert!(
            body.contains("SWEEP_BUDGET.store(SESSION_SCAN_MAX_SWEEPS")
                && body.contains("raise_sweep_request()"),
            "{owner} refills the budget, so it must raise a request too"
        );
    }
}

/// A bare session find may never veto an owner find.
///
/// Accepting an owner only if it matched a prior bare hit let one wrong bare hit veto every real
/// owner (2026-09-06: four rejections, zero cancellations, `owner 0x0`). Corroboration may stop
/// the scan early, never reject.
#[test]
fn a_bare_session_find_cannot_veto_an_owner_find() {
    let code = session_scan_code();
    let body = code
        .split_once("fn scan_for_session(base: usize")
        .expect("the windows scan_for_session must exist")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    assert!(
        !body.contains("unwrap_or(true)"),
        "the owner arm must not be conditional on a previous bare find agreeing with it -- that is \
         the veto that left a live run unable to cancel anything"
    );
    let returns_owned_first = body.find("owned.or_else(");
    assert!(
        returns_owned_first.is_some(),
        "the scan must prefer the shape that carries an owner over the shape that cannot act"
    );
    // A bare hit must be remembered rather than returned on sight, or the scan stops before it can
    // ever reach the owner it needs.
    assert!(
        body.contains("bare = Some((slot, candidate));"),
        "a bare session must be recorded and the scan continued, not returned immediately"
    );
}

/// No connected invasion may be cancelled because of where it is.
///
/// The narrowing lives in `lobby_publish`, where it costs a query rather than a connection. A
/// source scan for an absence, with assembled needles; `cancel_match` stays (no location verdict
/// may reach it).
#[test]
fn no_connected_invasion_is_cancelled_for_its_location() {
    let code = product_code();
    for needle in [
        format!("fn {}_pending_cancel(", "drive"),
        format!("fn {}_pending_cancel(", "arm"),
        format!("{}::Reject", "Verdict"),
    ] {
        assert!(
            !code.contains(&needle),
            "{needle} is back: a match that has already connected must not be cancelled for \
             being in the wrong place"
        );
    }
    // The one cancel that survives must be the player's, not a judgement about where they landed.
    let stopped = format!("{}::{}", "RejectReason", "PlayerStopped");
    assert!(
        code.contains(&stopped),
        "the surviving cancel path should be the player-initiated one; {stopped} is missing"
    );
}

/// Discarding a wrong shape-scan guess must not delete the differential snapshot.
///
/// The snapshot can only be taken while idle. Run br-20260909-194041-6558: 12,129 candidates, the
/// shape scan latched and discarded `0xce40038`, and the invasion found an empty list
/// (`MenuNeverOpened`, wrong block).
#[test]
fn discarding_a_bad_shape_guess_keeps_the_differential_snapshot() {
    let source = include_str!("session_scan.rs");
    let body = source
        .split_once("pub(super) fn invalidate_cached_session() {")
        .expect("the invalidation exists")
        .1
        .split_once("\n}")
        .expect("its body")
        .0;
    assert!(
        !body.contains("differential_scan::"),
        "invalidating the cached session must not touch the differential scan -- it is independent \
         evidence, and it cannot be retaken once a join is under way:\n{body}"
    );
}

/// A differential scan with nothing recorded has to say so.
///
#[test]
fn an_empty_differential_scan_reports_itself() {
    let source = include_str!("differential_scan.rs");
    let body = source
        .split_once("pub(super) fn narrow_to_changed(abi: &ersc::Abi) -> Option<usize> {")
        .expect("the narrowing exists")
        .1
        .split_once("\n    let before = candidates.len();")
        .expect("its empty-list guard comes before the retain")
        .0;
    assert!(
        body.contains("standalone_log"),
        "an empty candidate list must be logged where it is discovered:\n{body}"
    );
}

/// The sweeper must not retire on a session it could not prove.
///
/// A bare hit (look-alikes on five runs) must not end the sweeper. Run br-20260909-202153-5a46: a
/// join took 12,493 candidates to 8 but the thread had exited at boot on `0xbdd0038`.
#[test]
fn the_sweeper_does_not_retire_on_a_session_with_no_owner() {
    let source = include_str!("session_scan.rs");
    let body = source
        .split_once("fn sweep_until_answered(")
        .expect("the sweeper exists")
        .1;
    let bare = body
        .split_once("if owner != 0 {")
        .expect("the owner check exists")
        .1
        .split_once("await_sweep_request")
        .expect("the bare-session arm waits for another request rather than returning")
        .0;
    // Two returns: the sweeper retires only once it has an owner, including the
    // `owner_among(&[session])` arm (run br-20260916-101429-e595 declined every drive on a cached
    // `owner 0x0`).
    let returns = bare.matches("return;").count();
    assert!(
        returns <= 2,
        "the bare-session arm may return only after it has found an owner:\n{bare}"
    );
    if returns == 2 {
        assert!(
            bare.contains("owner_among(&[session])"),
            "a second return in the bare arm is only allowed for the owner lookup that makes the \
             answer complete:\n{bare}"
        );
    }
}

/// The externally-requested search must not demand a pointer the shipping build can never hold.
///
/// `OSM` is written only by an `ersc.dll` detour, all disabled (installing one faults at
/// `eldenring.exe+0x10043`); `ersc_owner_or_refuse` synthesizes a `this` from a session.
#[test]
fn requesting_a_search_asks_for_a_session_not_a_hooked_menu_object() {
    let source = filter_module_code();
    let body = source
        .split_once("pub fn request_invade() -> bool {")
        .expect("the export's backing function exists")
        .1
        .split_once("\n}")
        .expect("its body")
        .0;
    assert!(
        body.contains("resolve_session()"),
        "the precondition has to be a resolvable session:\n{body}"
    );
    assert!(
        !body.contains("OSM.load("),
        "gating on the hooked menu object closes the gate permanently under the shipping \
         configuration:\n{body}"
    );
}

/// A session at rest is idle, and discovery must say so in both directions.
///
/// With no join in flight a candidate reading `searching` or `cancelling` holds a constant. Run
/// br-20260909-213454-2c38 resolved `0x11500038` reading `0x23 cancelling` with no search.
#[test]
fn discovery_refuses_a_busy_candidate_while_nothing_is_happening() {
    let code = product_code();
    let body = code
        .split_once("fn identifies_a_session(")
        .expect("identifies_a_session must exist")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    assert!(
        body.contains("!JOIN_IN_FLIGHT.load(Ordering::SeqCst) && state != abi.state_idle"),
        "discovery has to refuse a candidate that is busy while no join is in flight:\n{body}"
    );
}

/// The player-driven stand-down, asserted from the source because the flags it clears are
/// process-global statics a host test cannot observe.
///
/// Both switches that mean "stop" must reach `stand_down_hunt`.
#[test]
fn both_off_switches_stand_the_hunt_down() {
    let hotkeys = include_str!("hotkeys.rs");
    assert!(
        hotkeys.contains("stand_down_hunt("),
        "the enable toggle key must stand the auto re-search down, or switching the filter off \
         leaves it starting searches the switch says it stopped"
    );
    let panel = include_str!("../settings_panel.rs");
    assert!(
        panel.contains("stand_down_hunt("),
        "the panel's `enabled` row is the same switch as the toggle key and owes the same promise"
    );
    let filter = FILTER_SOURCE;
    let body = filter
        .split_once("pub(crate) fn stand_down_hunt(")
        .expect("the stand-down is in this file")
        .1;
    let body = body.split_once("\n}").expect("it ends").0;
    for cleared in [
        "AUTO_SEARCH_ARMED.swap(false",
        "PENDING_REINVADE.store(false",
        "backoff.stand_down()",
        // The two surfaces, not just the machinery. A search the player stopped that goes on
        // naming one location a second is indistinguishable, from the chair, from one that never
        // stopped -- which is the report this line was added for on 2026-09-17.
        "search_banner::clear()",
        "banner::forget_last_announcement()",
    ] {
        assert!(
            body.contains(cleared),
            "standing down must clear `{cleared}` -- leaving any one of them set restarts the \
             search the player just stopped, or leaves the screen claiming it is still running"
        );
    }
}

/// A cancel the player asked for must leave the loop disarmed, and `cancel_match` armed it.
///
/// Its only caller passes `RejectReason::PlayerStopped`; run `br-20260918-032135-4b68` re-armed
/// and invaded unnarrowed (`hunt: decision=no_finger`) two milliseconds after idle.
#[test]
fn the_players_own_cancel_does_not_restart_the_search() {
    let code = product_code();
    let body = code
        .split_once("fn cancel_match(")
        .expect("the cancel action is in this module")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    let stopped_at = body.find("RejectReason::PlayerStopped").expect(
        "the player's own stop must be told apart from a rejected destination by name -- the \
         reason is already a parameter, and ignoring it is the whole defect",
    );
    let armed_at = body.find("rearm_reinvade(true)").expect(
        "a rejected destination must still continue the hunt: cancelling a match this filter \
         declined is the hunt, and removing that would end it on the first rejection",
    );
    assert!(
        stopped_at < armed_at,
        "the player's stop must be answered BEFORE the re-arm, or standing the hunt down and then \
         cancelling the live search puts the loop straight back up:\n{body}"
    );
    let branch = &body[stopped_at..armed_at];
    for cleared in [
        "AUTO_SEARCH_ARMED.store(false",
        "PENDING_REINVADE.store(false",
        "return true",
    ] {
        assert!(
            branch.contains(cleared),
            "the player-stopped branch must contain `{cleared}` -- disarming is not enough on its \
             own, because `stand_down_hunt` runs before the cancel is driven and anything that \
             armed the loop in between would outlive the stop:\n{branch}"
        );
    }
}

/// The finger's narrowing is the last thing a stand-down retires, after the search it narrowed.
///
/// Retired first, `FINGER_REACH_NONE` lets a query from the unwinding search reach everyone.
#[test]
fn the_finger_override_outlives_the_search_it_narrowed() {
    let code = product_code();
    let body = code
        .split_once("pub(crate) fn stand_down_hunt(")
        .expect("the stand-down is in this module")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    let cancel_at = body
        .find("cancel_live_search_for_player(")
        .expect("standing down must cancel the search that is running right now");
    let retire_at = body
        .find("set_finger_reach(FINGER_REACH_NONE)")
        .expect("standing down must retire the finger's override");
    assert!(
        cancel_at < retire_at,
        "the cancel must come BEFORE the override is retired -- reversed, the narrowing and the \
         reject filter come off a search that is still live:\n{body}"
    );
}

#[test]
fn the_connect_deadline_times_only_states_ersc_offers_a_cancel_row_for() {
    // Run br-20260915-025202-c779: a blocklist phase mapping called `0x16` (a landed invasion, 313
    // attempts dwelling 771ms to 465s) a connect, and the deadline fell through to
    // OPTIONSELECT_LEAVEWORLD into a hard lock. The timed set comes from ERSC's hide-predicate.
    let source = filter_module_code();
    let phase = source
        .split_once("fn connect_phase(")
        .expect("the phase mapping exists")
        .1
        .split_once("\n}")
        .expect("phase body")
        .0;
    assert!(
        phase.contains("cancel_row_offered"),
        "the timed set must come from ERSC's own Cancel-row predicate, not from a list here -- \
         a hand-written list drifts from the predicate and a blocklist times states nobody has \
         ever measured"
    );
    assert!(
        !phase.contains("0x16"),
        "the mapping must not name the in-world state at all; it is excluded by not being in the \
         predicate, which is the property that survives a Seamless renumber"
    );
    // Searching is in the predicate and must still be excluded from it by name.
    let searching_at = phase
        .find("state_searching")
        .expect("searching must be excluded explicitly");
    let offered_at = phase.find("cancel_row_offered").expect("checked above");
    assert!(
        searching_at < offered_at,
        "searching must be returned BEFORE the predicate is consulted -- ERSC draws a Cancel row \
         during a search, and timing it cancels healthy hunts in a quiet bracket"
    );
    // And an invasion that happened is never a connect, whatever states it unwinds through.
    let arrived_at = phase
        .find("INVASION_ACTUALLY_HAPPENED")
        .expect("a successful invasion must be recognised before any state is consulted");
    assert!(
        arrived_at < searching_at,
        "the success latch must be checked before the raw state, because a successful invasion \
         walks the same cancelling states a dead attempt does"
    );

    let watcher = source
        .split_once("fn watch_for_failed_connect(")
        .expect("the deadline watcher exists")
        .1
        .split_once("\n}\n")
        .expect("watcher body")
        .0;
    let armed_at = watcher
        .find("AUTO_SEARCH_ARMED")
        .expect("the watcher must only run while the hunt is armed");
    let observe_at = watcher
        .find("observe(")
        .expect("the watcher feeds the clock");
    assert!(
        armed_at < observe_at,
        "the armed check must come BEFORE any observation, or an attempt the player already \
         stopped is called lost and cancelled out from under them"
    );
    // The watcher must still refuse to act outside the Cancel-row set, even now that the only
    // thing left to act with is a log line: the refusal is what says the phase mapping was wrong.
    assert!(
        watcher.contains("!super::lock_report::cancel_row_offered"),
        "the watcher must keep the Cancel-row check, because reaching a state outside that set \
         means the mapping misjudged and that is worth saying out loud"
    );
    // And it must never drive a cancel again: the deadline was derived from runs this mod drove.
    assert!(
        !watcher.contains("cancel_stalled_attempt(session"),
        "the connect deadline must REPORT, never cancel. Restoring an action here requires a \
         dwell distribution measured with this mod not driving -- `--without er-invasion-warp` \
         makes that a one-command run"
    );
}

/// The `0x16` regression, asserted against the real code rather than against its source text.
///
/// Runs [`super::actions::connect_phase`] over the `const` `ersc::Abi` codes, `state_in_world`
/// included.
#[test]
fn the_deadline_never_classifies_a_live_invasion_as_a_connect() {
    use er_invasion_warp_core::attempt_verdict::Phase;

    let abi = &super::ersc::SUPPORTED[0];

    assert_ne!(
        super::actions::connect_phase(abi, abi.state_in_world),
        Phase::Connecting,
        "state_in_world ({:#06x}) is the player standing in the host's world -- timing it drove \
         OPTIONSELECT_LEAVEWORLD 1.5s into a successful invasion and hard-locked the game",
        abi.state_in_world
    );
    assert_ne!(
        super::actions::connect_phase(abi, abi.state_idle),
        Phase::Connecting,
        "an idle session has no attempt to call lost"
    );
    for settling in [
        abi.state_cancelling,
        crate::stall_watchdog::state::CANCEL_SETTLING,
    ] {
        assert_ne!(
            super::actions::connect_phase(abi, settling),
            Phase::Connecting,
            "state {settling:#06x} is a cancel already unwinding; answering it with another \
             cancel is what wedged a session for 30s"
        );
    }
    assert_eq!(
        super::actions::connect_phase(abi, abi.state_searching),
        Phase::Searching,
        "searching is unbounded by nature -- one measured search sat 280 seconds"
    );
    // And the states that are genuinely a connect in progress still are, or the feature is inert.
    // These are ERSC's own Cancel-row set minus searching, which is the set the mapping derives.
    for connecting in [0x0f_u32, 0x10, 0x12] {
        assert_eq!(
            super::actions::connect_phase(abi, connecting),
            Phase::Connecting,
            "state {connecting:#06x} is one ERSC draws a Cancel row for, so it is a connect the \
             player could already have called off"
        );
    }
    // Every state the success walk passes through on its way to the world is left alone. None is
    // in the Cancel-row set, and each was measured brief: 0x13 max 116ms, 0x14 max 183ms.
    for transient in [abi.state_offer_received, 0x14, 0x15] {
        assert_ne!(
            super::actions::connect_phase(abi, transient),
            Phase::Connecting,
            "state {transient:#06x} is a step of the successful join, not a stuck connect"
        );
    }
}

/// The everywhere rung must reach the caller as "add no filter", and nothing may turn it back
/// into a location.
///
/// A `None` for "everywhere" once met `.or(Some(centre))` (run br-20260915-173522-e76b asked for
/// the player's own tile 33 more times); a checked type replaced the `Option`.
#[test]
fn the_everywhere_rung_cannot_be_collapsed_back_into_a_location() {
    let source = include_str!("../lobby_publish.rs");
    let hunt = source
        .split_once("fn hunt_target()")
        .expect("hunt_target exists")
        .1;
    let body = &hunt[..hunt
        .find("\n    /// What one round of the widening search")
        .expect("hunt_target is followed by the RingStep definition")];
    assert!(
        body.contains("RingStep::Everywhere => None"),
        "the everywhere rung must reach the caller as None, which is what makes the query          unfiltered: {body}"
    );
    // The exact shape that swallowed it. `.or(` on the ring result restores a filter the rung
    // just dropped, and does it silently -- the banner and the log still say "everywhere".
    assert!(
        !body.contains(".or(Some("),
        "an `.or(Some(..))` on the ring result collapses the everywhere rung back into a tile:          {body}"
    );
    // And the fallback must stay distinguishable rather than being folded in with it.
    assert!(
        body.contains("RingStep::Unavailable => Some(centre)"),
        "an unbuildable ring must fall back to the single tile, not widen to everywhere: {body}"
    );
}

/// The three outcomes stay three. Collapsing `Unavailable` into `Everywhere` would widen the
/// search whenever the ring could not be read, which is the opposite failure and just as quiet.
#[test]
fn the_ring_step_type_keeps_its_three_outcomes() {
    let source = include_str!("../lobby_publish.rs");
    let decl = source
        .split_once("enum RingStep {")
        .expect("RingStep exists")
        .1;
    let body = &decl[..decl.find("\n    }").expect("RingStep closes")];
    for variant in ["Ask(String)", "Everywhere", "Unavailable"] {
        assert!(body.contains(variant), "RingStep lost {variant}: {body}");
    }
}

/// The second door onto `OPTIONSELECT_LEAVEWORLD` must be shut in `state_in_world`.
///
/// `drop_a_match_the_engine_has_already_failed` acts on `lobbyState == None`, which under Seamless
/// does not mean dead; checking only for idle hard-locked runs br-20260915-025202-c779 and
/// br-20260915-173901-7934. The refusal must precede the cancel.
#[test]
fn the_orphan_drop_refuses_a_player_standing_in_the_hosts_world() {
    let source = filter_module_code();
    let body = source
        .split_once("fn drop_a_match_the_engine_has_already_failed(")
        .expect("the orphan-drop path exists")
        .1;
    let body = &body[..body
        .find("\n#[cfg(windows)]\npub(crate) fn trace_join_progress")
        .expect("it is followed by trace_join_progress")];
    let refusal_at = body
        .find("if state == session.abi.state_in_world {")
        .expect("the in-world state must be refused by name, not by a set that might drift");
    let cancel_at = body
        .find("cancel_stalled_attempt_inner(")
        .expect("this path drives the cancel");
    assert!(
        refusal_at < cancel_at,
        "the in-world refusal must come BEFORE the cancel, or a live invasion falls through to \
         OPTIONSELECT_LEAVEWORLD -- which hard-locked two runs"
    );
    // And it must return rather than fall through having only logged.
    let arm = &body[refusal_at..cancel_at];
    assert!(
        arm.contains("return;"),
        "the in-world arm must return: {arm}"
    );
}

/// `state_in_world` is not in the set where Seamless draws its own Cancel row, which is exactly
/// why the orphan-drop path reached the LEAVEWORLD fallback. Pinned so that if the set is ever
/// widened to include it, the refusal above is re-examined rather than silently made redundant.
#[test]
fn the_cancel_row_is_not_offered_in_world() {
    let abi = &super::ersc::SUPPORTED[0];
    assert!(
        !super::lock_report::cancel_row_offered(abi.state_in_world),
        "if Seamless started drawing Cancel at {:#06x}, the fallback that hard-locks would no \
         longer be reached and the refusal beside it deserves another look",
        abi.state_in_world
    );
}

/// The effects key must not be gated on the map having moved.
///
/// Both pending values are decided before `publish_current_map`'s unchanged-block return.
#[test]
fn the_effects_key_is_decided_before_the_unchanged_map_returns() {
    let source = include_str!("../lobby_publish.rs");
    let body = source
        .split_once("pub fn publish_current_map()")
        .expect("the publish entry point exists")
        .1;
    let body = &body[..body
        .find("\n    /// Write one key, read it back")
        .expect("it is followed by write_one_key")];
    let effects_at = body
        .find("pending_effects()")
        .expect("the effects value must be computed here");
    let bail_at = body
        .find("return;")
        .expect("the nothing-to-say return exists");
    assert!(
        effects_at < bail_at,
        "pending_effects() must be called before the early return, or a host standing still \
         never republishes: {body}"
    );
    // And the return must require both to be empty. Gating on the map alone is the regression.
    let guard = &body[..bail_at];
    assert!(
        guard.contains("pending_map.is_none() && effects_value.is_none()"),
        "the tick may only be skipped when neither key has anything to say: {guard}"
    );
}

/// The two writes must not share a skip either. A map that has not moved says nothing about
/// whether an item was just used, and vice versa.
#[test]
fn the_two_keys_are_written_independently() {
    let source = include_str!("../lobby_publish.rs");
    let body = source
        .split_once("pub fn publish_current_map()")
        .expect("the publish entry point exists")
        .1;
    let body = &body[..body
        .find("\n    /// Write one key, read it back")
        .expect("it is followed by write_one_key")];
    for key in ["LOBBY_MAP_KEY", "LOBBY_HOST_EFFECTS_KEY"] {
        let at = body
            .find(key)
            .unwrap_or_else(|| panic!("{key} must be written from here: {body}"));
        let arm = &body[..at];
        assert!(
            arm.rfind("if let Some(value) =").is_some(),
            "{key} must be written under its own `if let`, not behind the other key's success"
        );
    }
}

/// The bracket picker is never a config key, on either side of the file.
///
/// A key could disagree with the row the player picked (`widen_to_anywhere`, 2026-09-18). Absence
/// is asserted in the parser, the struct and the shipped template.
#[test]
fn the_invade_bracket_never_reaches_the_config_file() {
    // Assembled rather than written out, for the reason this module's docs give: a needle spelled
    // in full would be found by a test that scans a file containing itself.
    let key: String = ["invade", "difficulty"].join("_");
    for (what, source) in [
        (
            "the parser",
            include_str!("../../../er-invasion-warp-core/src/local_invasion_config.rs"),
        ),
        (
            "the config struct",
            include_str!("../../../er-invasion-warp-core/src/local_invasion.rs"),
        ),
    ] {
        assert!(
            !source.contains(&key),
            "{what} names `{key}` -- a difficulty with a line in the file can go stale in one, and \
             that is the exact failure `widen_to_anywhere` was deleted for"
        );
    }
}

/// A click on either bracket row costs no write, and both are taken before the config lock.
///
/// Every other row on the panel goes through reload-clone-mutate-save. These two must not: they
/// are not config keys, so a save carrying one would either drop it silently or invent a line for
/// it.
#[test]
fn the_bracket_rows_are_applied_before_the_config_is_touched() {
    let panel = include_str!("../settings_panel.rs");
    let body = panel
        .split_once("fn apply_pending_edits()")
        .expect("the panel drains its edits here")
        .1;
    let body = body.split_once("\n}").expect("a function body").0;
    let lock_at = body
        .find("CONFIG.lock()")
        .expect("every other row is applied under the config lock");
    for axis in ["pick_level(", "pick_weapon("] {
        let at = body
            .find(axis)
            .unwrap_or_else(|| panic!("{axis} must be applied at all:\n{body}"));
        assert!(
            at < lock_at,
            "{axis} must be taken out of the drained edits before the config is locked -- behind \
             the lock it rides a read-modify-write that has no field to put it in:\n{body}"
        );
    }
}

/// The player's own bracket is read from memory, not latched off the wire.
///
/// The panel greys bands on the frame it opens, before any query. The chain goes through
/// `game_data_addr` (`scripts/frida/own-bracket-from-pgd.js` faulted on a raw rva, 2026-09-18).
#[test]
fn the_players_own_bracket_is_read_through_the_build_gate() {
    let source = include_str!("../invade_difficulty.rs");
    let body = source
        .split_once("pub fn own_bands()")
        .expect("the own-bracket read is in this module")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    assert!(
        body.contains("game_data_addr("),
        "the global must be read through the build gate, not at a raw `base + rva`:\n{body}"
    );
    assert!(
        body.contains("MAX_RUNE_LEVEL") && body.contains("MAX_WEAPON_UPGRADE"),
        "an implausible read must be refused rather than turned into a confident wrong bracket:\n\
         {body}"
    );
}

/// The far-half latch dies with the search that set it.
///
/// Both the player stopping and a fresh search arming clear it.
#[test]
fn the_far_half_latch_is_cleared_by_every_ending() {
    let leave = ["leave", "far", "half"].join("_");
    let enter = ["enter", "far", "half"].join("_");
    let stand_down = product_code();
    let body = stand_down
        .split_once("pub(crate) fn stand_down_hunt(")
        .expect("the stand-down is in this module")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    assert!(
        body.contains(&leave),
        "standing down must leave the far half, or the difficulty outlives the search:\n{body}"
    );
    let publish = include_str!("../lobby_publish.rs");
    let ladder = publish
        .split_once("pub fn restart_search_ladder()")
        .expect("a new search restarts the ladder")
        .1
        .split_once("\n    }")
        .expect("a function body")
        .0;
    assert!(
        ladder.contains(&leave),
        "arming a new search must leave the far half:\n{ladder}"
    );
    // And exactly one place may enter it: the handover is the near/far boundary, and a second
    // entry point would be a second definition of where the far half begins.
    let entries = FILTER_SOURCE.matches(&enter).count();
    assert_eq!(
        entries, 1,
        "the far half must be entered from the handover and nowhere else"
    );
}

/// The picked bracket, and every other band rewrite, reaches only a search a finger started.
///
/// The Lynchpin keeps its normal brackets. Its queries share the filter detour, so the predicate
/// that tells them apart is asked first by the rewrite and by the pick.
#[test]
fn only_a_fingers_search_has_its_band_rewritten() {
    let gate = ["applies", "to", "this", "search()"].join("_");
    let publish = include_str!("../lobby_publish.rs");
    let ladder = publish
        .split_once("fn band_ladder_value(")
        .expect("the band rewrite is in lobby_publish")
        .1
        .split_once("\n    }")
        .expect("a function body")
        .0;
    let first_code = ladder
        .lines()
        .skip(1)
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("//"))
        .expect("a body with code in it");
    assert!(
        first_code.contains(&gate),
        "the ownership test must come before the pick, the located host and the ladder are read; \
         the body opens with `{first_code}`"
    );
    let difficulty = include_str!("../invade_difficulty.rs");
    let band_for = difficulty
        .split_once("pub fn band_for(")
        .expect("the pick's own entry point")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    assert!(
        band_for.contains(&gate),
        "the pick must refuse a search no finger started on its own account:\n{band_for}"
    );
    let applies = difficulty
        .split_once(&format!("pub fn {}", gate.trim_end_matches("()")))
        .expect("the ownership predicate")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    for half in ["finger_reach()", "in_far_half()"] {
        assert!(
            applies.contains(half),
            "a finger's search is the finger's in both halves, so `{half}` must decide it:\n\
             {applies}"
        );
    }
}

/// The far-half latch is cleared by the session itself, not only by this DLL's own endings.
///
/// A far half that landed, or that Seamless gave up on, used to leave the latch standing until a
/// finger armed the next search -- and a Lynchpin search in between asked for the picked bracket.
#[test]
fn the_session_transition_tracer_ends_the_far_half() {
    let observe = ["observe", "session", "transition("].join("_");
    let filter = product_code();
    let body = filter
        .split_once("fn log_transition(")
        .expect("the transition tracer is in this module")
        .1
        .split_once("\n}")
        .expect("a function body")
        .0;
    assert!(
        body.contains(&observe),
        "every observed session change must reach the far-half latch:\n{body}"
    );
}
