//! Decides when a rejection is worth putting on screen, and what it should say.
//!
//! Pure policy, testable off the game. Seamless retries roughly every 20 seconds (2026-08-06), so
//! a place is announced only when it differs from the last thing announced.
//!
//! Every message is `outcome` then `\n` then `where` ("No invasion found (3/48 locations)" over
//! "Stormveil Castle"); `observe_arrival` puts the host on the second line. The banner draws two
//! lines (`er_gfx::announce_notice::make_notice_two_line`), enforced by
//! `no_message_is_more_than_the_two_lines_the_banner_can_draw`; an unknown second half is one line.

use core::fmt::Write as _;

use crate::invasion_warp::BlockKey;
use crate::local_invasion::RejectReason;

/// The longest host name the banner will carry.
///
/// A Steam persona can be 32 characters and the surface truncates, so the name is cut, not the
/// place.
pub const HOST_NAME_MAX_CHARS: usize = 20;

/// Append `<separator><host>` when the host is known.
///
/// A `None` host leaves the line unchanged. `separator` is `" -- "` beside a place, or a newline on
/// the arrival banner.
fn append_host(text: &mut String, host: Option<&str>, separator: &str) {
    let Some(host) = host else {
        return;
    };
    let host = host.trim();
    if host.is_empty() {
        return;
    }
    text.push_str(separator);
    for (index, character) in host.chars().enumerate() {
        if index == HOST_NAME_MAX_CHARS {
            text.push('\u{2026}');
            break;
        }
        text.push(character);
    }
}

/// A few words naming why a destination was refused, for the banner.
///
/// Reasons that lead to different actions (move, un-exclude, open the map) stay distinct. Terse:
/// an overrun is truncated.
#[must_use]
pub const fn reason_phrase(reason: RejectReason) -> &'static str {
    match reason {
        // A wrong block is routinely the same place in another player's world (2026-09-08:
        // `Rejected The First Step (elsewhere)` while standing in it), and both lead to the same
        // action: keep hunting.
        RejectReason::WrongBlock | RejectReason::WrongPlaceName => "another world",
        RejectReason::NotNamed => "not on your list",
        // Actionable in a way the others are not: the map has not been opened, so no destination
        // has a name and everything fails closed. Saying "unnamed" would read as the game's fault.
        RejectReason::CandidateUnnamed => "open your map",
        RejectReason::NothingToMatchAgainst => "open your map",
        RejectReason::ExcludedByUser => "you excluded it",
        // Not a rejection, and the banner has to stop saying it is: the player pressed the switch,
        // so the one fact they cannot already see is that the request landed rather than being
        // swallowed.
        RejectReason::PlayerStopped => "you stopped it",
    }
}

/// The last thing this banner said, so a repeat of it can stay quiet.
///
/// One enum, so a success and a rejection at the same place are each news after the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Announced {
    Rejected(u32, RejectReason),
    Succeeded(u32),
    /// The place the neighbourhood sweep stopped on, because somebody is hosting there.
    ///
    /// Nothing joined yet; apart from `Succeeded` so a later success there is not a repeat.
    FoundHost(u32),
    /// A destination the mod did not judge -- the filter's master switch is off, so this is the
    /// server's choice reported as-is.
    Arrived(u32),
    /// A connection that outlived every recorded success, carrying which attempt it was.
    ///
    /// The ordinal makes two failures in a row two pieces of news.
    Failed(u32),
    /// Which step of the widening search is being asked for, by ordinal (so a ring that comes
    /// back round to a tile is still news).
    Searching(usize),
    /// The search was armed and then dropped before a single query could go out.
    CannotSearch,
    /// The ring is spent and the search has dropped the location filter; announced once.
    SearchingEverywhere,
}

/// Tracks what was last announced so repeats can be suppressed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RejectNotice {
    /// The most recent announcement. `None` before the first one.
    last_announced: Option<Announced>,
    /// Rejections suppressed since that announcement, for the telemetry line.
    suppressed: usize,
}

impl RejectNotice {
    /// Announce which place the widening search is asking for, and how far through it is.
    ///
    /// `place` is the name when known; a tile id is never substituted, and an unknown place is one
    /// line. Returns `None` when this exact step was the last thing announced.
    pub fn observe_prefilter_step(
        &mut self,
        enabled: bool,
        ordinal: usize,
        total: usize,
        place: Option<&str>,
    ) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::Searching(ordinal));
        self.last_announced = Some(Announced::Searching(ordinal));
        self.suppressed = 0;
        if repeat || !enabled {
            return None;
        }
        // The first step is the player's own tile, and saying "1 of 9 nearby" about where they are
        // standing reads as a failure before anything has failed.
        if ordinal == 1 {
            return Some(match place {
                Some(name) => format!("Searching for an invasion\n{name}"),
                None => "Searching for an invasion where you are".to_string(),
            });
        }
        let nearby = total.saturating_sub(1);
        let progress = format!("No invasion found ({}/{nearby} locations)", ordinal - 1);
        Some(match place {
            Some(name) => format!("{progress}\n{name}"),
            None => progress,
        })
    }

    /// Say that an armed search was dropped before it could ask anybody (run
    /// br-20260916-040126-e719 said nothing after "Searching for an invasion in Foot of the Forge").
    #[must_use]
    pub fn observe_cannot_search(&mut self, enabled: bool) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::CannotSearch);
        self.last_announced = Some(Announced::CannotSearch);
        self.suppressed = 0;
        if repeat || !enabled {
            return None;
        }
        // Only what is measured: the search did not start. Why Seamless's networking is silent is
        // open (zero calls on all 38 matchmaking slots over 120s with hooks live, 331 of 344 runs
        // never declaring a lobby, our DLL set and the autoload ruled out by controls).
        Some("No invasion started".to_string())
    }

    pub fn observe_search_everywhere(
        &mut self,
        enabled: bool,
        nearby: usize,
        mod_only: bool,
    ) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::SearchingEverywhere);
        self.last_announced = Some(Announced::SearchingEverywhere);
        self.suppressed = 0;
        if repeat || !enabled {
            return None;
        }
        // With hunt on, the widened search still asks for a key only this mod's hosts publish (run
        // br-20260915-161554-f2a2: every match died at `0x12`; hunt off landed one in 27 seconds),
        // so it is not "everywhere".
        let reach = if mod_only {
            " -- but still only hosts running this mod"
        } else {
            ""
        };
        Some(match nearby {
            0 => format!("No nearby locations to search here -- looking everywhere instead{reach}"),
            1 => format!("No invasion where you are -- looking everywhere instead{reach}"),
            n => {
                format!("No invasion in {n} nearby locations -- looking everywhere instead{reach}")
            }
        })
    }

    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_announced: None,
            suppressed: 0,
        }
    }

    /// Feed one rejected destination. Returns the text to display, or `None` to stay silent.
    ///
    /// A disabled notice still advances the state. `place` is the area's name once the world map
    /// has been read this session, resolved by the caller.
    pub fn observe(
        &mut self,
        enabled: bool,
        block: u32,
        reason: RejectReason,
        place: Option<&str>,
        host: Option<&str>,
    ) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::Rejected(block, reason));
        self.last_announced = Some(Announced::Rejected(block, reason));
        if repeat {
            self.suppressed = self.suppressed.saturating_add(1);
            return None;
        }
        self.suppressed = 0;
        if !enabled {
            return None;
        }
        let mut text = String::new();
        // Where and why; the block id is the fallback before the map has been opened.
        let _ = writeln!(text, "Rejected ({})", reason_phrase(reason));
        match place {
            Some(place) if !place.is_empty() => text.push_str(place),
            _ => {
                let _ = write!(text, "{}", BlockKey::from_raw(block));
            }
        }
        append_host(&mut text, host, " -- ");
        Some(text)
    }

    /// Say the sweep found somebody, and where. The caller clears the ring's queue first.
    pub fn observe_found_host(
        &mut self,
        enabled: bool,
        block: u32,
        place: Option<&str>,
    ) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::FoundHost(block));
        self.last_announced = Some(Announced::FoundHost(block));
        // Finding somebody ends the run of rejections it followed, exactly as a success does.
        self.suppressed = 0;
        if repeat || !enabled {
            return None;
        }
        // "Asking", not "invading": Seamless's connect can fail afterwards (run
        // `br-20260917-224518-f81b`: fifteen restarts, no connect), and only its own message may
        // claim the arrival.
        Some(match place {
            Some(place) if !place.is_empty() => {
                format!("Found a host -- asking Seamless to join\n{place}")
            }
            // Before the world map has been read nothing has a name, so the id is the fallback --
            // the same trade every other line here makes, for the same reason.
            _ => format!(
                "Found a host -- asking Seamless to join\n{}",
                BlockKey::from_raw(block)
            ),
        })
    }

    /// Say that nobody anywhere is publishing a place, so there is nothing to search near or far.
    ///
    /// One pre-flight query found no host anywhere carrying a block id, so the neighbourhood was
    /// not asked (unlike [`Self::observe_search_everywhere`]). `nearby_only` is the row the player
    /// pressed and changes both halves of the sentence (run `br-20260917-183537-0445`).
    pub fn observe_nothing_to_search(
        &mut self,
        enabled: bool,
        nearby_only: bool,
    ) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::SearchingEverywhere);
        self.last_announced = Some(Announced::SearchingEverywhere);
        self.suppressed = 0;
        if repeat || !enabled {
            return None;
        }
        Some(if nearby_only {
            "Nobody is hosting nearby -- nothing to invade".to_string()
        } else {
            "Nobody is hosting nearby or far -- invading as usual".to_string()
        })
    }

    pub fn observe_success(
        &mut self,
        enabled: bool,
        block: u32,
        place: Option<&str>,
        host: Option<&str>,
    ) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::Succeeded(block));
        self.last_announced = Some(Announced::Succeeded(block));
        // A success ends the run of rejections it followed; the count belongs to that run.
        self.suppressed = 0;
        if repeat || !enabled {
            return None;
        }
        let mut text = String::new();
        // Says the outcome first and the place second, exactly like the rejection line, so the two
        // read as the same banner reporting opposite results rather than as two unrelated messages.
        text.push_str("Invasion successful\n");
        match place {
            Some(place) if !place.is_empty() => text.push_str(place),
            // Before the world map has been read nothing has a name, so the id is the fallback --
            // the same trade the rejection line makes, for the same reason.
            _ => {
                let _ = write!(text, "{}", BlockKey::from_raw(block));
            }
        }
        append_host(&mut text, host, " -- ");
        Some(text)
    }

    /// Feed a destination that arrived while the filter was switched off.
    ///
    /// Worded as a statement of fact, not approval: the mod did not choose this destination.
    pub fn observe_arrival(
        &mut self,
        enabled: bool,
        block: u32,
        place: Option<&str>,
        host: Option<&str>,
    ) -> Option<String> {
        // An arrival is fed once per landed match, so it is never a repeat (run
        // `br-20260919-003230-d6e8`: two consecutive arrivals at `0x0b050000` were swallowed).
        self.last_announced = Some(Announced::Arrived(block));
        self.suppressed = 0;
        if !enabled {
            return None;
        }
        // The place and the player, and nothing else. This is the last line of the search and the
        // only one that names a person, so the verb in front of it was doing no work -- by the
        // time it paints, the fade to the host's world has already started and the player can see
        // perfectly well that they are invading. What they cannot see is who, or where.
        let mut text = String::new();
        match place {
            Some(place) if !place.is_empty() => text.push_str(place),
            _ => {
                let _ = write!(text, "{}", BlockKey::from_raw(block));
            }
        }
        append_host(&mut text, host, "\n");
        Some(text)
    }

    /// Feed an attempt the deadline called lost. Returns the text to display, or `None`.
    ///
    /// `attempt` (owned by the caller) distinguishes one failed hunt from the next. No place: join
    /// data never arrived.
    pub fn observe_failure(&mut self, enabled: bool, attempt: u32) -> Option<String> {
        let repeat = self.last_announced == Some(Announced::Failed(attempt));
        self.last_announced = Some(Announced::Failed(attempt));
        // A failure ends the run of rejections it followed, exactly as a success does; the count
        // belongs to that run.
        self.suppressed = 0;
        if repeat || !enabled {
            return None;
        }
        // Worded as the outcome first, like the other three, so the banner reads as one surface
        // reporting four results rather than four unrelated messages. "No connection" rather than
        // "timed out" on purpose: Seamless's timeout has not fired yet, and claiming it had would
        // be reporting something this mod did not observe.
        Some("Invasion failed -- no connection".to_string())
    }

    /// How many rejections have been suppressed since the last announcement.
    #[must_use]
    pub const fn suppressed(&self) -> usize {
        self.suppressed
    }

    /// Forget what was last announced, so the next rejection speaks up again.
    ///
    /// Called when a search ends — a new hunt is a new question, and the first rejection of it is
    /// worth hearing even if it lands somewhere announced during the previous one.
    pub fn reset(&mut self) {
        self.last_announced = None;
        self.suppressed = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every message here is at most two lines, and the place is always the last of them.
    ///
    /// The field holds two lines of `MenuFont_01` (`er_gfx::announce_notice::make_notice_two_line`).
    #[test]
    fn no_message_is_more_than_the_two_lines_the_banner_can_draw() {
        const PLACE: &str = "Stormveil Castle";
        const HOST: &str = "Paperplane";

        let mut notice = RejectNotice::default();
        let mut said = vec![
            notice.observe_prefilter_step(true, 1, 9, Some(PLACE)),
            notice.observe_prefilter_step(true, 4, 9, Some(PLACE)),
            notice.observe_prefilter_step(true, 5, 9, None),
        ];
        notice.reset();
        said.push(notice.observe(
            true,
            LIMGRAVE,
            RejectReason::WrongBlock,
            Some(PLACE),
            Some(HOST),
        ));
        notice.reset();
        said.push(notice.observe_found_host(true, LIMGRAVE, Some(PLACE)));
        notice.reset();
        said.push(notice.observe_success(true, LIMGRAVE, Some(PLACE), Some(HOST)));
        notice.reset();
        said.push(notice.observe_arrival(true, LIMGRAVE, Some(PLACE), Some(HOST)));
        notice.reset();
        said.push(notice.observe_cannot_search(true));
        notice.reset();
        said.push(notice.observe_search_everywhere(true, 48, false));
        notice.reset();
        said.push(notice.observe_nothing_to_search(true, true));
        notice.reset();
        said.push(notice.observe_failure(true, 1));

        for text in said.into_iter().flatten() {
            let lines: Vec<&str> = text.lines().collect();
            assert!(
                (1..=2).contains(&lines.len()),
                "the banner draws two lines and clips a third: {text:?}"
            );
            if lines.len() == 2 {
                assert!(
                    !lines[1].is_empty(),
                    "a trailing newline is a blank second line, not a second line: {text:?}"
                );
                assert!(
                    lines[1].starts_with(PLACE) || lines[1].starts_with(HOST),
                    "the second line is the place (or, on the arrival banner, the host): {text:?}"
                );
            }
        }
    }

    /// The first step is where the player is standing, and must not read as a failure.
    #[test]
    fn the_first_step_does_not_announce_a_failure_before_anything_failed() {
        let mut notice = RejectNotice::default();
        let said = notice
            .observe_prefilter_step(true, 1, 9, Some("Liurnia Lake Shore"))
            .expect("the first step is news");
        assert!(said.contains("Liurnia Lake Shore"));
        assert!(
            !said.contains("No invasion"),
            "step one is the search starting, not a place that came back empty: {said}"
        );
    }

    /// From the second step on, the count is what resolves the ambiguity.
    #[test]
    fn a_later_step_counts_the_nearby_locations_excluding_the_centre() {
        let mut notice = RejectNotice::default();
        notice.observe_prefilter_step(true, 1, 9, None);
        let said = notice
            .observe_prefilter_step(true, 4, 9, Some("Stormhill"))
            .expect("a new ordinal is news");
        assert!(
            said.contains("(3/8 locations)"),
            "the centre is not a nearby location: {said}"
        );
        assert_eq!(
            said.lines().nth(1),
            Some("Stormhill"),
            "the place gets its own line: {said}"
        );
    }

    /// A tile id is never shown in place of a name.
    ///
    #[test]
    fn a_missing_name_leaves_the_count_rather_than_showing_a_tile_id() {
        let mut notice = RejectNotice::default();
        notice.observe_prefilter_step(true, 1, 9, None);
        let said = notice
            .observe_prefilter_step(true, 2, 9, None)
            .expect("a new ordinal is news");
        assert!(said.contains("(1/8 locations)"));
        assert!(
            !said.contains("m60"),
            "no tile id may reach a player: {said}"
        );
        assert_eq!(
            said.lines().count(),
            1,
            "with no name there is no second line to write: {said}"
        );
    }

    /// Re-asking for the same step does not repaint the banner every frame.
    #[test]
    fn the_same_step_twice_is_announced_once() {
        let mut notice = RejectNotice::default();
        assert!(notice.observe_prefilter_step(true, 2, 9, None).is_some());
        assert!(notice.observe_prefilter_step(true, 2, 9, None).is_none());
        assert!(
            notice.observe_prefilter_step(true, 3, 9, None).is_some(),
            "moving on is news again"
        );
    }

    /// With the notice switched off the search still advances, silently.
    #[test]
    fn a_disabled_notice_announces_nothing_but_still_tracks_the_step() {
        let mut notice = RejectNotice::default();
        assert_eq!(notice.observe_prefilter_step(false, 2, 9, None), None);
        assert_eq!(
            notice.observe_prefilter_step(true, 2, 9, None),
            None,
            "the step was still recorded, so re-announcing it would be a repeat"
        );
    }

    const LIMGRAVE: u32 = 0x3c2a_2400; // m60_42_36_00

    /// The host is an addition to the line, never a replacement for the place.
    ///
    #[test]
    fn a_known_host_is_named_after_the_place_on_all_three_lines() {
        for text in [
            RejectNotice::default()
                .observe(
                    true,
                    LIMGRAVE,
                    RejectReason::WrongPlaceName,
                    Some("Limgrave"),
                    Some("energygod18"),
                )
                .expect("a first rejection speaks"),
            RejectNotice::default()
                .observe_success(true, LIMGRAVE, Some("Limgrave"), Some("energygod18"))
                .expect("a first success speaks"),
            RejectNotice::default()
                .observe_arrival(true, LIMGRAVE, Some("Limgrave"), Some("energygod18"))
                .expect("a first arrival speaks"),
        ] {
            let place = text.find("Limgrave").expect("the place survives: {text}");
            let host = text.find("energygod18").expect("the host is named: {text}");
            assert!(place < host, "place first, host second: {text}");
        }
    }

    /// An unknown host leaves the place standing alone, with no verb in front of it.
    #[test]
    fn an_unknown_host_leaves_the_place_alone() {
        assert_eq!(
            RejectNotice::default().observe_arrival(true, LIMGRAVE, Some("Limgrave"), None),
            Some("Limgrave".to_owned())
        );
        assert_eq!(
            RejectNotice::default().observe_arrival(true, LIMGRAVE, Some("Limgrave"), Some("  ")),
            Some("Limgrave".to_owned()),
            "a blank name is not a name"
        );
    }

    /// A maximal persona name must not push the place off a surface that truncates rather than
    /// wraps.
    #[test]
    fn a_long_host_name_is_cut_and_the_place_survives() {
        let text = RejectNotice::default()
            .observe_arrival(
                true,
                LIMGRAVE,
                Some("Limgrave"),
                Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            )
            .expect("a first arrival speaks");
        assert!(text.starts_with("Limgrave\n"), "{text}");
        assert!(text.ends_with('\u{2026}'), "the cut is visible: {text}");
        let name = text
            .split_once('\n')
            .expect("the arrival banner puts the host on its own line: {text}")
            .1;
        assert_eq!(
            name.chars().filter(|c| *c == 'a').count(),
            HOST_NAME_MAX_CHARS,
            "{text}"
        );
    }
    const ELSEWHERE: u32 = 0x1501_0000; // m21_01_00_00

    /// A different block is routinely the same place in another player's world, and the banner has
    /// to say so. Reported live 2026-09-08: standing in The First Step, the notice read
    /// `Rejected The First Step (elsewhere)` -- naming the place the player was looking at and
    /// then calling it somewhere else.
    #[test]
    fn a_wrong_block_is_reported_as_another_world_not_as_elsewhere() {
        // The name of this test is the contract, and for a while the assertion under it read
        // "cancelled" while the name promised "another world" -- a test that could never fail and
        // never tell the truth. The banner already opens with `Rejected`, so a second word for the
        // same action says nothing; the fact the player cannot see is which world it was.
        for reason in [RejectReason::WrongBlock, RejectReason::WrongPlaceName] {
            assert_eq!(reason_phrase(reason), "another world");
        }
        // The reasons that lead somewhere else must stay distinguishable, or this has traded one
        // confusion for a worse one: these three each ask the player to do a different thing.
        assert_eq!(reason_phrase(RejectReason::NotNamed), "not on your list");
        assert_eq!(
            reason_phrase(RejectReason::ExcludedByUser),
            "you excluded it"
        );
        assert_eq!(
            reason_phrase(RejectReason::CandidateUnnamed),
            "open your map"
        );
    }

    #[test]
    fn the_first_rejection_at_a_place_is_announced() {
        let mut notice = RejectNotice::new();
        let text = notice
            .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
            .expect("announced");
        assert!(text.contains("m60_42_36_00"), "names the place: {text}");
        assert!(text.starts_with("Rejected"), "says what happened: {text}");
    }

    #[test]
    fn a_named_area_is_printed_instead_of_the_block_id() {
        let mut notice = RejectNotice::new();
        let text = notice
            .observe(
                true,
                LIMGRAVE,
                RejectReason::WrongPlaceName,
                Some("Limgrave"),
                None,
            )
            .expect("announced");
        assert!(text.contains("Limgrave"), "names the area: {text}");
        assert!(
            !text.contains("m60_42_36_00"),
            "the raw block id must not survive alongside the name -- the banner is one short line \
             and the id is the part a player cannot read: {text}"
        );
        assert!(
            text.contains("another world"),
            "still says what happened: {text}"
        );
    }

    #[test]
    fn the_block_id_is_the_fallback_when_nothing_has_a_name_yet() {
        // Before the world map is opened nothing has a name, which is the same condition that makes
        // `area` mode fail closed. A rejection with no place at all would be worse than an
        // unfriendly one, so the id stays as the fallback rather than being dropped.
        let mut notice = RejectNotice::new();
        let text = notice
            .observe(
                true,
                LIMGRAVE,
                RejectReason::NothingToMatchAgainst,
                None,
                None,
            )
            .expect("announced");
        assert!(text.contains("m60_42_36_00"), "{text}");
        assert!(text.contains("open your map"), "{text}");
    }

    #[test]
    fn an_empty_name_falls_back_rather_than_printing_nothing() {
        // A resolver that returns Some("") would otherwise render "Rejected  (elsewhere)", which
        // reads as a bug in the mod rather than as a rejection.
        let mut notice = RejectNotice::new();
        let text = notice
            .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, Some(""), None)
            .expect("announced");
        assert!(text.contains("m60_42_36_00"), "{text}");
    }

    /// The point of the module. Seamless retries every ~20s and the same wrong place recurs; a
    /// banner every time is wallpaper, and a notification the player ignores is worse than none.
    #[test]
    fn consecutive_rejections_at_the_same_place_stay_silent() {
        let mut notice = RejectNotice::new();
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
                .is_some()
        );
        for _ in 0..20 {
            assert_eq!(
                notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None),
                None
            );
        }
        assert_eq!(notice.suppressed(), 20);
    }

    #[test]
    fn a_different_place_is_new_information_and_is_announced() {
        let mut notice = RejectNotice::new();
        notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None);
        let text = notice
            .observe(true, ELSEWHERE, RejectReason::WrongPlaceName, None, None)
            .expect("announced");
        assert!(text.contains("m21_01_00_00"), "{text}");
        assert_eq!(
            notice.suppressed(),
            0,
            "the suppressed run resets on a change"
        );
    }

    /// Returning somewhere announced earlier is announced again: the player's question is where
    /// they are being sent now, not where they have ever been sent.
    #[test]
    fn returning_to_an_earlier_place_announces_again() {
        let mut notice = RejectNotice::new();
        notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None);
        notice.observe(true, ELSEWHERE, RejectReason::WrongPlaceName, None, None);
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
                .is_some()
        );
    }

    /// Disabled must still advance the state. Otherwise switching the option on mid-session would
    /// announce a place the player was rejected from minutes ago, as though it had just happened.
    #[test]
    fn disabled_stays_silent_but_still_tracks_where_we_are() {
        let mut notice = RejectNotice::new();
        assert_eq!(
            notice.observe(false, LIMGRAVE, RejectReason::WrongPlaceName, None, None),
            None
        );
        // Same place, now enabled: still silent, because we already know we are being sent there.
        assert_eq!(
            notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None),
            None
        );
        // Somewhere new, though, is genuinely new.
        assert!(
            notice
                .observe(true, ELSEWHERE, RejectReason::WrongPlaceName, None, None)
                .is_some()
        );
    }

    /// A fresh search is a fresh question; the first rejection of it is worth hearing again.
    #[test]
    fn a_reset_makes_the_next_rejection_speak_up() {
        let mut notice = RejectNotice::new();
        notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None);
        assert_eq!(
            notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None),
            None
        );
        notice.reset();
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
                .is_some()
        );
        assert_eq!(notice.suppressed(), 0);
    }

    /// The banner is width-bounded by the donor string's allocation, so the text has to stay short
    /// or it is silently truncated. Checked across every reason, not one -- the bound is only
    /// meaningful if it holds for the longest phrase, and adding a wordier reason later is exactly
    /// how this would regress unnoticed.
    #[test]
    fn every_message_stays_short_enough_for_the_banner() {
        for reason in [
            RejectReason::WrongBlock,
            RejectReason::WrongPlaceName,
            RejectReason::NotNamed,
            RejectReason::CandidateUnnamed,
            RejectReason::NothingToMatchAgainst,
            RejectReason::ExcludedByUser,
        ] {
            let mut notice = RejectNotice::new();
            let text = notice
                .observe(true, LIMGRAVE, reason, None, None)
                .expect("announced");
            assert!(
                text.chars().count() <= 40,
                "banner text must stay short; {reason:?} gave {} chars: {text}",
                text.chars().count()
            );
            assert!(
                text.contains("m60_42_36_00"),
                "still names the place: {text}"
            );
        }
    }

    /// The reason is the whole point of the notice: Where alone does not tell the player whether to
    /// move, un-exclude a place, or open their map.
    #[test]
    fn the_message_names_why_not_just_where() {
        let mut notice = RejectNotice::new();
        let excluded = notice
            .observe(true, LIMGRAVE, RejectReason::ExcludedByUser, None, None)
            .expect("announced");
        assert!(excluded.contains("excluded"), "{excluded}");
        let mut notice = RejectNotice::new();
        let elsewhere = notice
            .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
            .expect("announced");
        assert_ne!(
            excluded, elsewhere,
            "different causes must read differently"
        );
    }

    /// A different reason at the same place is new information -- the place stopped being refused
    /// for the old cause -- so it is announced rather than suppressed as a repeat.
    #[test]
    fn a_new_reason_at_the_same_place_is_announced() {
        let mut notice = RejectNotice::new();
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
                .is_some()
        );
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::ExcludedByUser, None, None)
                .is_some()
        );
    }

    #[test]
    fn a_success_is_announced_with_the_place_name() {
        let mut notice = RejectNotice::new();
        let text = notice
            .observe_success(true, LIMGRAVE, Some("Limgrave"), None)
            .expect("announced");
        assert!(
            text.starts_with("Invasion successful"),
            "says what happened: {text}"
        );
        assert!(text.contains("Limgrave"), "names the place: {text}");
    }

    #[test]
    fn a_success_falls_back_to_the_block_id_like_a_rejection_does() {
        let mut notice = RejectNotice::new();
        let text = notice
            .observe_success(true, LIMGRAVE, None, None)
            .expect("announced");
        assert!(text.contains("m60_42_36_00"), "{text}");
        let empty = RejectNotice::new()
            .observe_success(true, LIMGRAVE, Some(""), None)
            .expect("announced");
        assert!(
            empty.contains("m60_42_36_00"),
            "an empty name must not print nothing: {empty}"
        );
    }

    #[test]
    fn a_success_clears_the_rejection_latch_so_a_later_rejection_speaks() {
        // The reported bug. Rejected at a place, invaded successfully, rejected at that same place
        // again: the third event is news and was being swallowed as a repeat of the first.
        let mut notice = RejectNotice::new();
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
                .is_some()
        );
        assert!(
            notice
                .observe_success(true, ELSEWHERE, None, None)
                .is_some()
        );
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
                .is_some(),
            "a rejection after a success is new information, not a repeat"
        );
    }

    #[test]
    fn a_success_after_rejections_is_always_announced() {
        let mut notice = RejectNotice::new();
        for _ in 0..5 {
            notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None);
        }
        assert!(
            notice
                .observe_success(true, LIMGRAVE, Some("Limgrave"), None)
                .is_some(),
            "arriving where you were previously rejected is the whole point of the hunt"
        );
    }

    #[test]
    fn the_same_success_twice_stays_quiet() {
        let mut notice = RejectNotice::new();
        assert!(notice.observe_success(true, LIMGRAVE, None, None).is_some());
        assert!(
            notice.observe_success(true, LIMGRAVE, None, None).is_none(),
            "one arrival, one banner"
        );
    }

    #[test]
    fn a_success_clears_the_suppressed_run_it_ended() {
        let mut notice = RejectNotice::new();
        notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None);
        notice.observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None);
        assert_eq!(notice.suppressed(), 1);
        notice.observe_success(true, LIMGRAVE, None, None);
        assert_eq!(notice.suppressed(), 0, "the run of rejections is over");
    }

    #[test]
    fn a_disabled_notice_still_advances_on_success() {
        // Turning the option on mid-session must not replay an arrival from minutes ago.
        let mut notice = RejectNotice::new();
        assert!(
            notice
                .observe_success(false, LIMGRAVE, None, None)
                .is_none()
        );
        assert!(
            notice.observe_success(true, LIMGRAVE, None, None).is_none(),
            "the state advanced while silent, so this is still the same arrival"
        );
    }

    #[test]
    fn an_arrival_is_announced_when_the_filter_is_switched_off() {
        let mut notice = RejectNotice::new();
        let text = notice
            .observe_arrival(true, LIMGRAVE, Some("Limgrave"), None)
            .expect("announced");
        assert!(text.contains("Limgrave"), "names the place: {text}");
        assert!(
            !text.contains("successful") && !text.contains("Rejected"),
            "an unjudged arrival must claim neither a verdict nor an outcome: {text}"
        );
    }

    #[test]
    fn an_arrival_falls_back_to_the_block_id_like_the_others() {
        let mut notice = RejectNotice::new();
        let text = notice
            .observe_arrival(true, LIMGRAVE, None, None)
            .expect("announced");
        assert!(text.contains("m60_42_36_00"), "{text}");
    }

    /// Two invasions into the same place are two lines, not one.
    #[test]
    fn every_arrival_speaks_even_into_the_same_place_twice() {
        let mut notice = RejectNotice::new();
        assert!(notice.observe_arrival(true, LIMGRAVE, None, None).is_some());
        assert!(
            notice.observe_arrival(true, LIMGRAVE, None, None).is_some(),
            "the second invasion into the same block is still an invasion"
        );
        assert!(
            notice
                .observe_arrival(true, ELSEWHERE, None, None)
                .is_some()
        );
    }

    /// The search-side lines keep the rule the arrival gave up, because they are the ones Seamless
    /// repeats. Asserted here so the change above cannot quietly spread to them.
    #[test]
    fn a_repeated_rejection_is_still_suppressed() {
        let mut notice = RejectNotice::new();
        let reject = |notice: &mut RejectNotice| {
            notice.observe(true, LIMGRAVE, RejectReason::WrongBlock, None, None)
        };
        assert!(reject(&mut notice).is_some());
        assert!(
            reject(&mut notice).is_none(),
            "Seamless retries the same wrong destination every twenty seconds"
        );
    }

    #[test]
    fn an_arrival_and_a_verdict_do_not_suppress_each_other() {
        // The three kinds share one latch, so each must count as news after either other kind.
        let mut notice = RejectNotice::new();
        assert!(notice.observe_arrival(true, LIMGRAVE, None, None).is_some());
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongPlaceName, None, None)
                .is_some(),
            "a rejection after an arrival at the same block is a different statement"
        );
        assert!(
            notice.observe_success(true, LIMGRAVE, None, None).is_some(),
            "and so is an arrival that became a real invasion"
        );
    }

    /// A disabled notice paints nothing and still advances the latch the other two kinds read.
    #[test]
    fn a_disabled_notice_paints_nothing_and_still_advances() {
        let mut notice = RejectNotice::new();
        assert!(
            notice
                .observe_arrival(false, LIMGRAVE, None, None)
                .is_none(),
            "the switch is off, so nothing paints"
        );
        // The latch moved even though nothing painted, which is what keeps the search-side lines
        // judging against what actually happened rather than against the last thing they said.
        assert!(
            notice
                .observe(true, LIMGRAVE, RejectReason::WrongBlock, None, None)
                .is_some(),
            "a rejection after an arrival is news, whatever the arrival did on screen"
        );
    }
    /// The rung that was invisible. Announced once, then suppressed -- it is re-derived on every
    /// query round, and repainting the banner every fifteen seconds is what the shared latch
    /// exists to prevent.
    #[test]
    fn widening_to_everywhere_is_announced_once_and_then_suppressed() {
        let mut notice = RejectNotice::new();
        assert_eq!(
            notice.observe_search_everywhere(true, 48, false).as_deref(),
            Some("No invasion in 48 nearby locations -- looking everywhere instead")
        );
        assert_eq!(notice.observe_search_everywhere(true, 48, false), None);
        assert_eq!(notice.observe_search_everywhere(true, 48, false), None);
    }

    /// A ring of one is a legacy dungeon, where the radius could never have applied. Saying
    /// "no invasion in 0 nearby locations" there would be arithmetic rather than English.
    #[test]
    fn a_ring_with_no_neighbours_says_so_instead_of_counting_zero() {
        let mut notice = RejectNotice::new();
        let text = notice
            .observe_search_everywhere(true, 0, false)
            .expect("the first escalation is news");
        assert!(
            text.contains("No nearby locations to search here"),
            "{text}"
        );
        assert!(!text.contains('0'), "{text}");
    }

    /// A step between two exhaustions makes the second one news again, the same way two failed
    /// connections in a row are two pieces of news rather than one repeated.
    #[test]
    fn a_step_between_two_exhaustions_unsuppresses_the_second() {
        let mut notice = RejectNotice::new();
        assert!(notice.observe_search_everywhere(true, 8, false).is_some());
        assert!(
            notice
                .observe_prefilter_step(true, 2, 9, Some("Limgrave"))
                .is_some()
        );
        assert!(notice.observe_search_everywhere(true, 8, false).is_some());
    }

    /// Gated on the same option as every other banner: somebody who turned notices off does not
    /// start getting them because their search widened.
    #[test]
    fn the_widened_search_banner_respects_the_notice_switch() {
        let mut notice = RejectNotice::new();
        assert_eq!(notice.observe_search_everywhere(false, 48, false), None);
    }

    /// `Nearby only` may not be told an invasion is coming (run `br-20260917-183537-0445` landed in
    /// `0x0a000000` from an anchor of `0x3d302d00`).
    #[test]
    fn nearby_only_is_not_promised_an_invasion_it_will_not_get() {
        let mut notice = RejectNotice::new();
        let said = notice
            .observe_nothing_to_search(true, true)
            .expect("the first notice is always shown");
        assert!(
            said.contains("nearby"),
            "the row searched nearby, so the notice must say so: {said}"
        );
        assert!(
            !said.contains("far"),
            "`Nearby only` never asked about far: {said}"
        );
        assert!(
            !said.contains("invading"),
            "nothing is being invaded, and saying so is the defect: {said}"
        );
    }

    /// The other row keeps its wording, because for it the sentence is true: `Both near and far`
    /// really does hand over to an unfiltered Seamless search once the near half is exhausted.
    #[test]
    fn near_and_far_still_says_it_is_invading_as_usual() {
        let mut notice = RejectNotice::new();
        let said = notice
            .observe_nothing_to_search(true, false)
            .expect("the first notice is always shown");
        assert!(said.contains("far"), "{said}");
        assert!(said.contains("invading"), "{said}");
    }
}
