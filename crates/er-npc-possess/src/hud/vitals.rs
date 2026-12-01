//! The creature's `CSChrDataModule` vitals to the HUD's `FrontEndViewValues`: six copied, two
//! computed as the game computes them.
//!
//! # The two computed fields
//!
//! `UpdatePlayerComponents` calls for `maxRecoverableHp` and `hpMax`. Both callees are leaves,
//! byte-identical in 1.16.2, 1.17 and 2.7.2.0, so the loads are done here:
//!
//! | callee | 1.16.2 | 1.17 | 2.7.2.0 | whole body |
//! |---|---|---|---|---|
//! | `GetMaxRecoverableHp` | `0x140437280` | `0x1404377e0` | `0x140437870` | `cvttss2si eax,[rcx+0x160]` ; `add eax,[rcx+0x138]` ; `ret` |
//! | `GethpMaxUncapped` | `0x1404372c0` | `0x140437820` | `0x1404378b0` | `mov eax,[rcx+0x140]` ; `ret` |
//!
//! # `hpMax` is a deficit
//!
//! The view's `hpMax` is `GethpMaxUncapped(data) - data.hpMax`, uncapped minus capped: the lost
//! max, drawn as the bar's darkened tail. For a creature both come from the same `NpcParam.hp`
//! (1.16.2 `FUN_140438a50`, 2.7.2.0 `0x140439040`), so the field is zero and the bar is full.
//!
//! # Creatures have stamina and do not have FP
//!
//! Measured against the shipped 1.17 `regulation.bin`, all 7,045 `NpcParam` rows:
//!
//! * `stamina` (`NpcParam+0xf4`) is > 1 on 7,043 (50 for most bosses, 100 Gideon, 150 the Grafted
//!   Scion; the two exceptions have `hp == 0`). It regenerates: 1.16.2 `FUN_1404016d0` tops it up
//!   every frame from `GetStaminaRecoverySpeed`, called by `EnemyIns::Update` with no player gate.
//! * `mp` (`NpcParam+0x28`, the source of `fpMax`) is 0 on 6,989 and on every boss checked; the 56
//!   rows with FP are almost all merchants.
//!
//! `CSChrDataModule`'s constructor defaults these to 1 and 1.16.2 `FUN_140438a50` overwrites them
//! with the param, so [`EMPTY_POOL_MAX`] catches both.
//!
//! # An empty pool
//!
//! Rendered as 0 out of a max clamped up to 1. `1/1` would draw a full bar, and `0/0` is unsafe:
//! `UpdatePlayerComponents` only ever runs on the main player, whose `fpMax` is never zero, so an
//! integer `fp * width / fpMax` downstream could `#DE` (`INFERRED`: no such consumer was read).

// Pure; ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

/// At or below this, a pool is absent: the constructor's 1 or the param's 0. The smallest non-zero
/// `mp` in the shipped param table is 50.
pub(crate) const EMPTY_POOL_MAX: i32 = 1;

/// The floor an empty pool's maximum is clamped to.
const EMPTY_POOL_FLOOR: i32 = 1;

/// The eight fields read from the possessed creature's `CSChrDataModule`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Source {
    /// `+0x138 hp`.
    pub(crate) hp: i32,
    /// `+0x13c hpMax` -- the effective maximum, the capped one.
    pub(crate) hp_max: i32,
    /// `+0x140 hpMaxUncapped` -- the bar's width.
    pub(crate) hp_max_uncapped: i32,
    /// `+0x160 recoverableHpLeft`, the rally pool, the one float in the set.
    pub(crate) recoverable_hp: f32,
    /// `+0x148 fp`.
    pub(crate) fp: i32,
    /// `+0x14c fpMax`.
    pub(crate) fp_max: i32,
    /// `+0x154 stamina`.
    pub(crate) stamina: i32,
    /// `+0x158 staminaMax`.
    pub(crate) stamina_max: i32,
}

/// The eight ints written into `FrontEndViewValues`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) player_hp: i32,
    pub(crate) max_recoverable_hp: i32,
    /// The lost max, not the max. See the module docs.
    pub(crate) hp_max: i32,
    pub(crate) hp_max_uncapped: i32,
    pub(crate) fp: i32,
    pub(crate) fp_max: i32,
    pub(crate) stamina: i32,
    pub(crate) stamina_max: i32,
}

/// Whether a pool is worth drawing, which is a thing the derived report says out loud.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pool {
    /// The creature has a real pool; the bar shows it.
    Populated,
    /// `NpcParam` gave it nothing (or nothing but the constructor default); the bar is emptied.
    Empty,
}

impl Pool {
    /// Classify one maximum.
    #[must_use]
    pub(crate) const fn of(max: i32) -> Self {
        if max <= EMPTY_POOL_MAX {
            Self::Empty
        } else {
            Self::Populated
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Populated => "populated",
            Self::Empty => "empty",
        }
    }
}

impl Source {
    /// Turn the creature's vitals into the eight ints the HUD reads.
    #[must_use]
    pub(crate) fn view(&self) -> View {
        let (fp, fp_max) = Self::pool(self.fp, self.fp_max);
        let (stamina, stamina_max) = Self::pool(self.stamina, self.stamina_max);
        View {
            player_hp: self.hp,
            max_recoverable_hp: self.max_recoverable_hp(),
            // Wrapping, as the game's `sub` does.
            hp_max: self.hp_max_uncapped.wrapping_sub(self.hp_max),
            hp_max_uncapped: self.hp_max_uncapped,
            fp,
            fp_max,
            stamina,
            stamina_max,
        }
    }

    /// `GetMaxRecoverableHp`, inlined: `cvttss2si(recoverableHpLeft) + hp`.
    ///
    /// `as i32` truncates like `cvttss2si`; they differ only on NaN and past `i32::MAX`.
    #[must_use]
    fn max_recoverable_hp(&self) -> i32 {
        let recoverable = self.recoverable_hp as i32;
        recoverable.wrapping_add(self.hp)
    }

    /// The empty-pool rule, applied to one `(current, max)` pair. See the module docs.
    #[must_use]
    const fn pool(current: i32, max: i32) -> (i32, i32) {
        match Pool::of(max) {
            Pool::Populated => (current, max),
            Pool::Empty => (0, EMPTY_POOL_FLOOR),
        }
    }

    /// Does this creature have an FP bar worth drawing?
    #[must_use]
    pub(crate) const fn fp_pool(&self) -> Pool {
        Pool::of(self.fp_max)
    }

    /// ...and a stamina bar. True for all but two shipped `NpcParam` rows.
    #[must_use]
    pub(crate) const fn stamina_pool(&self) -> Pool {
        Pool::of(self.stamina_max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Margit-shaped creature, from the real param row `21300014` (hp 2521, mp 0, stamina 50).
    fn a_boss() -> Source {
        Source {
            hp: 2100,
            hp_max: 2521,
            hp_max_uncapped: 2521,
            recoverable_hp: 0.0,
            fp: 0,
            fp_max: 0,
            stamina: 40,
            stamina_max: 50,
        }
    }

    /// The straight copies, and that possessing a boss puts its numbers on the bar.
    #[test]
    fn a_boss_drives_the_hp_and_stamina_bars_with_its_own_numbers() {
        let view = a_boss().view();
        assert_eq!(view.player_hp, 2100);
        assert_eq!(
            view.hp_max_uncapped, 2521,
            "the bar is the creature's width"
        );
        assert_eq!(view.stamina, 40);
        assert_eq!(view.stamina_max, 50);
    }

    #[test]
    fn hp_max_is_the_lost_maximum_and_is_zero_when_nothing_is_lost() {
        assert_eq!(a_boss().view().hp_max, 0);
        let cursed = Source {
            hp_max: 1800,
            hp_max_uncapped: 2521,
            ..a_boss()
        };
        assert_eq!(cursed.view().hp_max, 721);
        assert_eq!(
            cursed.view().hp_max_uncapped,
            2521,
            "the width does not shrink; the dark segment grows"
        );
    }

    /// The rally end is `trunc(recoverableHpLeft) + hp`, transcribing `GetMaxRecoverableHp`.
    #[test]
    fn the_rally_end_is_the_truncated_pool_added_to_current_hp() {
        let rallying = Source {
            hp: 500,
            recoverable_hp: 123.9,
            ..a_boss()
        };
        assert_eq!(
            rallying.view().max_recoverable_hp,
            623,
            "truncates, not rounds"
        );
        assert_eq!(a_boss().view().max_recoverable_hp, 2100);
    }

    /// `mp` is 0 for every boss, so this is the common case.
    #[test]
    fn an_fp_pool_of_zero_becomes_an_empty_bar_and_never_a_zero_maximum() {
        let view = a_boss().view();
        assert_eq!(view.fp, 0);
        assert_eq!(
            view.fp_max, 1,
            "the maximum is floored to 1; a zero maximum is what could divide-fault"
        );
        assert_eq!(a_boss().fp_pool(), Pool::Empty);
    }

    #[test]
    fn a_pool_left_at_the_constructor_default_of_one_is_also_emptied() {
        let defaulted = Source {
            fp: 1,
            fp_max: 1,
            stamina: 1,
            stamina_max: 1,
            ..a_boss()
        };
        let view = defaulted.view();
        assert_eq!((view.fp, view.fp_max), (0, 1), "not a full 1/1 bar");
        assert_eq!((view.stamina, view.stamina_max), (0, 1));
        assert_eq!(defaulted.fp_pool(), Pool::Empty);
        assert_eq!(defaulted.stamina_pool(), Pool::Empty);
    }

    #[test]
    fn a_real_pool_passes_through_untouched() {
        let merchant = Source {
            fp: 30,
            fp_max: 50,
            ..a_boss()
        };
        let view = merchant.view();
        assert_eq!((view.fp, view.fp_max), (30, 50));
        assert_eq!(merchant.fp_pool(), Pool::Populated);
        assert_eq!(Pool::of(2), Pool::Populated);
        assert_eq!(Pool::of(EMPTY_POOL_MAX), Pool::Empty);
        assert_eq!(Pool::of(0), Pool::Empty);
        assert_eq!(Pool::of(-1), Pool::Empty, "a negative max is not a pool");
    }

    #[test]
    fn stamina_is_normally_populated_and_the_degenerate_rows_still_behave() {
        assert_eq!(a_boss().stamina_pool(), Pool::Populated);
        let degenerate = Source {
            hp: 0,
            hp_max: 0,
            hp_max_uncapped: 0,
            stamina: 0,
            stamina_max: 0,
            ..a_boss()
        };
        let view = degenerate.view();
        assert_eq!((view.stamina, view.stamina_max), (0, 1));
        assert_eq!(view.hp_max, 0, "no width, no deficit");
    }

    /// A despawning creature can be read mid-teardown; nothing may panic in the detour.
    #[test]
    fn extreme_values_wrap_rather_than_panic() {
        let nonsense = Source {
            hp: i32::MAX,
            hp_max: i32::MIN,
            hp_max_uncapped: i32::MAX,
            recoverable_hp: f32::MAX,
            fp: i32::MIN,
            fp_max: i32::MAX,
            stamina: i32::MIN,
            stamina_max: i32::MAX,
        };
        let view = nonsense.view();
        assert_eq!(view.hp_max_uncapped, i32::MAX);
        assert_eq!(view.fp_max, i32::MAX, "a huge max is still a real pool");
        // NaN truncates to 0 under `as`, so the rally end is just current HP.
        let nan = Source {
            recoverable_hp: f32::NAN,
            hp: 10,
            ..a_boss()
        };
        assert_eq!(nan.view().max_recoverable_hp, 10);
    }

    #[test]
    fn the_pool_states_have_distinct_names() {
        assert_ne!(Pool::Populated.name(), Pool::Empty.name());
    }
}
