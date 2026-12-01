//! What the four buttons do right now, on screen, while you are wearing something.
//!
//! The attack-set page is a mode, and without this panel it has no on-screen indicator (its log
//! lines and `er-npc-possess.derived.toml` are not visible in a full-screen game).
//!
//! This module is the state and the text, pure and host-tested; [`crate::overlay`] draws it.
//!
//! The game thread owns the [`Dispatcher`] under the engine's lock, so it publishes a `Copy`,
//! heap-free [`Banner`] when the content changes (possession start, a page turn, possession end)
//! and the render thread copies it under a short lock; [`showing`] is an atomic ahead of it.

// Pure state and formatting, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::moveset::dispatch::{Dispatcher, Hand, Input};
use crate::moveset::table::Reach;
use crate::settings::{Bucket, ButtonSettings};

/// How many drawn frames a hand's header stays highlighted after a page turn (3.0 s at 60 fps,
/// 1.25 s at 144). Drawn frames, not wall time: `scripts/check-no-timeouts.py` bans
/// `Instant::elapsed()` gates, and a frame count cannot expire while the game is not presenting.
pub(crate) const FLASH_FRAMES: u32 = 180;

/// What one button leads with on the current page. `lead` is `None` for an empty bucket (25 of the
/// 408 creatures have no attack animations), drawn as `--`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lead {
    pub(crate) input: Input,
    pub(crate) bucket: Bucket,
    /// The animation id the next press fires from a standing start, or `None` for an empty bucket.
    pub(crate) lead: Option<i32>,
    pub(crate) reach: Reach,
    /// A grab initiator (153 of 9426 shipped moves).
    pub(crate) grab: bool,
}

impl Lead {
    /// `  r1  light     3000 close` -- one button, padded into a column. The animation id is the
    /// token the log and `er-npc-possess.derived.toml` use.
    pub(crate) fn line(&self) -> String {
        let mut out = format!("  {:<3} {:<9} ", self.input.name(), self.bucket.name());
        match self.lead {
            Some(fire) => {
                let _ = write!(out, "{fire}");
                // `Unknown` reach is offered in every band, so it is not printed.
                if self.reach != Reach::Unknown {
                    let _ = write!(out, " {}", self.reach.name());
                }
                if self.grab {
                    out.push_str(" grab");
                }
            }
            None => out.push_str("--"),
        }
        out
    }
}

/// One hand: the set it is on, out of how many, and what its two buttons do on that set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BannerHand {
    pub(crate) hand: Hand,
    /// 1-based, as the player is shown it and as the log prints it.
    pub(crate) page: u16,
    pub(crate) pages: u16,
    pub(crate) leads: [Lead; 2],
}

impl BannerHand {
    /// `R 2/17`, `R 1/1 (one set)`, or `R no attack sets`.
    pub(crate) fn header(&self) -> String {
        let initial = match self.hand {
            Hand::Right => 'R',
            Hand::Left => 'L',
        };
        // Only [`Banner::absent`] produces zero; `Dispatcher::pages` floors at one.
        if self.pages == 0 {
            format!("{initial} no attack sets")
        } else if self.pages <= 1 {
            format!("{initial} 1/1 (one set)")
        } else {
            format!("{initial} {}/{}", self.page, self.pages)
        }
    }
}

/// Everything the on-screen panel draws, as of the last time the content changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Banner {
    pub(crate) chr_id: u32,
    /// The creature's name, or `""` when the catalogue does not name this id.
    pub(crate) name: &'static str,
    /// So the footer names the page keys as bound.
    pub(crate) buttons: ButtonSettings,
    pub(crate) hands: [BannerHand; 2],
    /// The hand whose page just turned, if this publish was a page turn.
    pub(crate) flash: Option<Hand>,
}

impl Banner {
    /// Read the dispatcher's current page state. Pure -- no globals, no game memory.
    pub(crate) fn from_dispatcher(
        chr_id: u32,
        name: &'static str,
        dispatcher: &Dispatcher,
        flash: Option<Hand>,
    ) -> Self {
        let buttons = dispatcher.buttons();
        let lead_of = |input: Input| {
            let entry = dispatcher.leads_with(input);
            Lead {
                input,
                bucket: input.bucket(buttons),
                lead: entry.map(|entry| entry.fire),
                reach: entry.map_or(Reach::Unknown, |entry| entry.reach),
                grab: entry.is_some_and(|entry| !entry.throws.is_empty()),
            }
        };
        let hand_of = |hand: Hand| {
            let inputs = hand.inputs();
            BannerHand {
                hand,
                page: dispatcher.page(hand) + 1,
                pages: dispatcher.pages(hand),
                leads: [lead_of(inputs[0]), lead_of(inputs[1])],
            }
        };
        Self {
            chr_id,
            name,
            buttons,
            hands: [hand_of(Hand::Right), hand_of(Hand::Left)],
            flash,
        }
    }

    /// The panel for a creature with no shipped moveset, so "nothing to fire" is distinguishable
    /// from a panel that failed to draw.
    pub(crate) fn absent(chr_id: u32, name: &'static str, buttons: ButtonSettings) -> Self {
        let lead_of = |input: Input| Lead {
            input,
            bucket: input.bucket(buttons),
            lead: None,
            reach: Reach::Unknown,
            grab: false,
        };
        let hand_of = |hand: Hand| {
            let inputs = hand.inputs();
            BannerHand {
                hand,
                page: 0,
                pages: 0,
                leads: [lead_of(inputs[0]), lead_of(inputs[1])],
            }
        };
        Self {
            chr_id,
            name,
            buttons,
            hands: [hand_of(Hand::Right), hand_of(Hand::Left)],
            flash: None,
        }
    }

    /// `c4500 Flying Dragon`, or just `c4500` for an id the catalogue does not name.
    pub(crate) fn title(&self) -> String {
        if self.name.is_empty() {
            format!("c{:04}", self.chr_id)
        } else {
            format!("c{:04} {}", self.chr_id, self.name)
        }
    }

    /// The page keys as bound, only for hands with a second set; `None` when neither has one.
    pub(crate) fn footer(&self) -> Option<String> {
        let mut parts = Vec::new();
        for hand in &self.hands {
            if hand.pages <= 1 {
                continue;
            }
            let (initial, binding) = match hand.hand {
                Hand::Right => (
                    'R',
                    crate::settings::binding_text(
                        self.buttons.page_right,
                        self.buttons.pad_page_right,
                    ),
                ),
                Hand::Left => (
                    'L',
                    crate::settings::binding_text(
                        self.buttons.page_left,
                        self.buttons.pad_page_left,
                    ),
                ),
            };
            parts.push(format!("{initial} = {binding}"));
        }
        if parts.is_empty() {
            return None;
        }
        Some(format!("page   {}", parts.join("   ")))
    }
}

/// `[hud] pages`, mirrored for the render thread and refreshed every tick so it is live.
static ENABLED: AtomicBool = AtomicBool::new(true);
/// Lock-free "is there anything to draw". [`publish`] stores then raises it and [`clear`] lowers
/// it then drops the banner, so it is never true while [`PUBLISHED`] is `None`; a false negative
/// lasts at most one frame.
static SHOWING: AtomicBool = AtomicBool::new(false);
static PUBLISHED: Mutex<Option<Published>> = Mutex::new(None);

/// The banner plus the drawn frames of header highlight it has left.
struct Published {
    banner: Banner,
    flash_frames: u32,
}

fn published() -> std::sync::MutexGuard<'static, Option<Published>> {
    // A poisoned lock means a publish panicked (already logged); draw what it left.
    PUBLISHED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Mirror `[hud] pages` for the render thread. Called every tick.
pub(crate) fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Is there a panel to draw? Checked by the renderer before it takes any lock, and by the caller
/// that decides whether the overlay has to exist yet.
pub(crate) fn showing() -> bool {
    SHOWING.load(Ordering::Relaxed) && ENABLED.load(Ordering::Relaxed)
}

/// Publish what the buttons do now. `Banner::flash` names the hand whose page key caused this, if
/// any, and gives the header its [`FLASH_FRAMES`] of highlight.
pub(crate) fn publish(banner: Banner) {
    let flash_frames = if banner.flash.is_some() {
        FLASH_FRAMES
    } else {
        0
    };
    *published() = Some(Published {
        banner,
        flash_frames,
    });
    SHOWING.store(true, Ordering::Relaxed);
}

/// Take the panel down; called from every path that ends a possession.
pub(crate) fn clear() {
    SHOWING.store(false, Ordering::Relaxed);
    *published() = None;
}

/// The current panel, and whether the hand named by `Banner::flash` is still highlighted. `None`
/// when nothing is possessed or `[hud] pages` is off.
///
/// Consumes one frame of that highlight: the renderer calls it once per drawn frame, so an
/// undrawn frame spends none.
pub(crate) fn take_frame() -> Option<(Banner, bool)> {
    if !showing() {
        return None;
    }
    let mut guard = published();
    let published = guard.as_mut()?;
    let lit = published.flash_frames > 0;
    published.flash_frames = published.flash_frames.saturating_sub(1);
    Some((published.banner, lit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moveset::dispatch::PageTurn;
    use crate::moveset::table::parse_line;
    use crate::settings::MappingSettings;

    /// Two right-hand sets and one left-hand set, so the paged header, the one-set header and an
    /// empty bucket are all exercised by one creature.
    fn dispatcher() -> Dispatcher {
        let moveset = parse_line("9001 3000:0:0:1 3001:0:1:1 3010:1:0:1 3011:1:1:1 3100:2:0:3")
            .expect("well-formed test line")
            .1;
        Dispatcher::new(
            moveset,
            MappingSettings::default(),
            ButtonSettings::default(),
        )
    }

    /// The set the player is on is in the text.
    #[test]
    fn the_header_names_the_set_and_how_many_there_are() {
        let mut engine = dispatcher();
        let banner = Banner::from_dispatcher(9001, "Test Beast", &engine, None);
        assert_eq!(banner.hands[0].header(), "R 1/2");
        assert_eq!(banner.title(), "c9001 Test Beast");

        assert_eq!(
            engine.turn_page(Hand::Right),
            PageTurn::Turned { page: 2, pages: 2 }
        );
        let turned = Banner::from_dispatcher(9001, "Test Beast", &engine, Some(Hand::Right));
        assert_eq!(turned.hands[0].header(), "R 2/2");
        assert_eq!(turned.flash, Some(Hand::Right));
    }

    /// A hand with one set says so.
    #[test]
    fn a_hand_with_one_set_says_so_rather_than_printing_a_bare_one_of_one() {
        let engine = dispatcher();
        let banner = Banner::from_dispatcher(9001, "", &engine, None);
        assert_eq!(banner.hands[1].header(), "L 1/1 (one set)");
        assert_eq!(banner.title(), "c9001");
    }

    /// An empty bucket draws a dash.
    #[test]
    fn a_button_whose_bucket_is_empty_draws_a_dash_rather_than_vanishing() {
        let engine = dispatcher();
        let banner = Banner::from_dispatcher(9001, "", &engine, None);
        let movement = banner.hands[1].leads[1];
        assert_eq!(movement.bucket, Bucket::Movement);
        assert_eq!(movement.lead, None);
        assert!(
            movement.line().ends_with("--"),
            "an empty bucket must draw a dash: {}",
            movement.line()
        );
        let light = banner.hands[0].leads[0];
        assert_eq!(light.lead, Some(3000));
        assert!(light.line().contains("3000"), "{}", light.line());
        assert!(light.line().contains("light"), "{}", light.line());
    }

    /// The footer names the bound page keys, only for hands with a second set.
    #[test]
    fn the_footer_names_the_bound_page_keys_and_is_omitted_when_nothing_pages() {
        let engine = dispatcher();
        let footer = Banner::from_dispatcher(9001, "", &engine, None)
            .footer()
            .expect("the right hand has two sets, so the footer applies");
        assert!(footer.contains("R = Right"), "{footer}");
        assert!(
            !footer.contains("L ="),
            "the left hand has one set, so naming its page key would be an instruction that does \
             nothing: {footer}"
        );

        let single = parse_line("9002 3000:0:0:1")
            .expect("well-formed test line")
            .1;
        let engine = Dispatcher::new(
            single,
            MappingSettings::default(),
            ButtonSettings::default(),
        );
        assert_eq!(
            Banner::from_dispatcher(9002, "", &engine, None).footer(),
            None,
            "a creature with one set on each hand has no page key to advertise"
        );
    }

    /// A creature with no shipped moveset still gets a panel that says so.
    #[test]
    fn a_creature_with_no_shipped_moveset_gets_a_panel_that_says_so() {
        let banner = Banner::absent(1234, "", ButtonSettings::default());
        for hand in &banner.hands {
            assert_eq!(
                hand.header().chars().skip(2).collect::<String>(),
                "no attack sets"
            );
            for lead in &hand.leads {
                assert_eq!(lead.lead, None);
                assert!(lead.line().ends_with("--"), "{}", lead.line());
            }
        }
        assert_eq!(
            banner.footer(),
            None,
            "there is no set to page to, so naming the page key would be an instruction that \
             cannot work"
        );
    }

    /// `[hud] pages` hides and restores the panel live. One test because these share the
    /// process-wide `PUBLISHED` and tests run in parallel.
    #[test]
    fn the_config_switch_hides_the_panel_live_and_the_flash_decays_over_drawn_frames() {
        let mut engine = dispatcher();
        set_enabled(true);
        publish(Banner::from_dispatcher(9001, "", &engine, None));
        assert!(showing());
        let (_, lit) = take_frame().expect("published");
        assert!(
            !lit,
            "a possession start is not a change, so nothing highlights"
        );

        set_enabled(false);
        assert!(!showing());
        assert!(
            take_frame().is_none(),
            "the switch must hide it immediately"
        );

        set_enabled(true);
        assert!(
            take_frame().is_some(),
            "and give it back without a republish"
        );

        // Lit for exactly FLASH_FRAMES drawn frames.
        engine.turn_page(Hand::Right);
        publish(Banner::from_dispatcher(
            9001,
            "",
            &engine,
            Some(Hand::Right),
        ));
        for frame in 0..FLASH_FRAMES {
            let (banner, lit) = take_frame().expect("published");
            assert!(lit, "frame {frame} of {FLASH_FRAMES} must still be lit");
            assert_eq!(banner.flash, Some(Hand::Right));
        }
        let (_, lit) = take_frame().expect("the panel outlives its highlight");
        assert!(!lit, "the highlight ends; the panel does not");

        // Hiding it does not spend the highlight.
        publish(Banner::from_dispatcher(
            9001,
            "",
            &engine,
            Some(Hand::Right),
        ));
        set_enabled(false);
        for _ in 0..FLASH_FRAMES {
            assert!(take_frame().is_none());
        }
        set_enabled(true);
        let (_, lit) = take_frame().expect("published");
        assert!(lit, "the highlight was withheld, not burned");

        clear();
        assert!(!showing());
        assert!(take_frame().is_none());
    }
}
