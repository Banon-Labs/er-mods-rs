//! The run of world markers laid along a route, and the rule for when it is a new run.
//!
//! Ungated so `cargo test` compiles it; consumed only by the Windows build.

#![cfg_attr(not(windows), allow(dead_code))]

use crate::geometry;

/// One placed marker: where it is, and (on Windows) the handle that removes it. Only the handle is
/// windows-gated, so the pruning arithmetic stays host-testable.
#[derive(Default)]
pub(crate) struct Placed {
    pub(crate) at: [f32; 3],
    #[cfg(windows)]
    pub(crate) handle: Option<crate::sfx::Marker>,
}

/// A trail of world markers, laid a few per pass from the player outwards, and abandoned the
/// moment the route changes. Laying a whole route per refresh piled stones on top of each other
/// in the first live run.
#[derive(Default)]
pub(crate) struct Trail {
    /// Every marker position for the current route, in order from the player outwards.
    spots: Vec<[f32; 3]>,
    /// How many of them have been spawned.
    laid: usize,
    /// The markers currently in the world, in the order they were laid.
    placed: Vec<Placed>,
}

impl Trail {
    /// Point this trail at a new route, if it is actually a different one; returns whether the
    /// trail was restarted.
    pub(crate) fn retarget(&mut self, spots: Vec<[f32; 3]>) -> bool {
        if same_route(&self.spots, &spots) {
            return false;
        }
        self.spots = spots;
        self.laid = 0;
        true
    }

    pub(crate) fn placed_count(&self) -> usize {
        self.placed.len()
    }

    /// How many placed markers, from the start, are behind `player`.
    ///
    /// "Behind" is by trail order: everything before the nearest marker. Distance alone would tear
    /// down the far end of a route that doubles back past you, as a corkscrew does.
    pub(crate) fn stale_prefix(&self, player: [f32; 3], keep_behind: f32) -> usize {
        let Some(nearest) = self
            .placed
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                let (a, b) = (
                    geometry::length(geometry::sub(a.at, player)),
                    geometry::length(geometry::sub(b.at, player)),
                );
                a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(index, _)| index)
        else {
            return 0;
        };
        let keep = if keep_behind.is_finite() && keep_behind > 0.0 {
            let spacing = self.spacing().max(f32::EPSILON);
            (keep_behind / spacing).ceil() as usize
        } else {
            0
        };
        nearest.saturating_sub(keep)
    }

    /// Distance between consecutive markers, measured from the trail itself.
    fn spacing(&self) -> f32 {
        self.spots
            .windows(2)
            .map(|pair| geometry::length(geometry::sub(pair[1], pair[0])))
            .find(|step| *step > f32::EPSILON)
            .unwrap_or(1.0)
    }

    /// The half-open range of spots the next pass should lay.
    pub(crate) fn batch_bounds(&self, batch: usize) -> (usize, usize) {
        let from = self.laid;
        (from, (from + batch).min(self.spots.len()))
    }

    pub(crate) fn finished(&self) -> bool {
        self.laid >= self.spots.len()
    }
}

#[cfg(windows)]
impl Trail {
    /// Spawn the next few markers, keeping each handle so it can be removed again.
    ///
    /// # Safety
    ///
    /// Must be called on the game thread.
    pub(crate) unsafe fn lay_next(
        &mut self,
        fxr_id: u32,
        variant: crate::sfx::SpawnVariant,
        batch: usize,
    ) -> usize {
        let (from, to) = self.batch_bounds(batch);
        let mut placed = 0;
        for index in from..to {
            let at = self.spots[index];
            // SAFETY: game thread, as this function's own contract requires.
            let Some(handle) = (unsafe { crate::sfx::spawn_tracked(fxr_id, at, variant) }) else {
                // The SFX manager is not up; retry from here next pass.
                break;
            };
            self.placed.push(Placed {
                at,
                handle: Some(handle),
            });
            placed += 1;
        }
        self.laid = from + placed;
        placed
    }

    /// Remove every marker this trail placed. Returns how many went.
    ///
    /// # Safety
    ///
    /// Must be called on the game thread.
    pub(crate) unsafe fn clear_placed(&mut self) -> usize {
        let mut removed = 0;
        for mut placed in std::mem::take(&mut self.placed) {
            if let Some(handle) = placed.handle.take() {
                // SAFETY: game thread; this handle came from `crate::sfx::spawn_tracked`.
                unsafe { crate::sfx::despawn(handle) };
                removed += 1;
            }
        }
        removed
    }

    /// Remove the markers you have already walked past. Returns how many went.
    ///
    /// # Safety
    ///
    /// Must be called on the game thread.
    pub(crate) unsafe fn prune_behind(&mut self, player: [f32; 3], keep_behind: f32) -> usize {
        let stale = self.stale_prefix(player, keep_behind);
        if stale == 0 {
            return 0;
        }
        let mut removed = 0;
        for mut placed in self.placed.drain(..stale).collect::<Vec<_>>() {
            if let Some(handle) = placed.handle.take() {
                // SAFETY: game thread; this handle came from `crate::sfx::spawn_tracked`.
                unsafe { crate::sfx::despawn(handle) };
                removed += 1;
            }
        }
        removed
    }
}

/// Are these two marker runs the same trail? Compared position by position, within a tolerance:
/// every refresh is a fresh navmesh answer.
fn same_route(previous: &[[f32; 3]], next: &[[f32; 3]]) -> bool {
    /// How far a marker may move before the trail counts as a different one. A target walking
    /// about wobbles its route by several metres; at 1.0 m ordinary re-plans restarted the trail.
    const MOVED_METERS: f32 = 5.0;
    previous.len() == next.len()
        && previous
            .iter()
            .zip(next)
            .all(|(a, b)| geometry::length(geometry::sub(*a, *b)) <= MOVED_METERS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(count: usize) -> Vec<[f32; 3]> {
        (0..count).map(|i| [i as f32 * 4.0, 0.0, 0.0]).collect()
    }

    #[test]
    fn an_unchanged_route_does_not_lay_a_second_trail_over_the_first() {
        let mut trail = Trail::default();
        assert!(trail.retarget(route(6)));
        trail.laid = trail.spots.len();
        assert!(
            !trail.retarget(route(6)),
            "an unchanged route must not restart"
        );
        assert!(trail.finished(), "and must not lay another marker");
    }

    #[test]
    fn navmesh_jitter_is_not_a_new_route() {
        let mut trail = Trail::default();
        trail.retarget(route(4));
        let jittered: Vec<[f32; 3]> = route(4)
            .into_iter()
            .map(|p| [p[0] + 0.01, p[1] - 0.02, p[2] + 0.005])
            .collect();
        assert!(!trail.retarget(jittered));
    }

    #[test]
    fn a_moved_route_restarts_and_abandons_the_rest_of_the_old_one() {
        let mut trail = Trail::default();
        trail.retarget(route(10));
        trail.laid = 3;
        let moved: Vec<[f32; 3]> = route(10)
            .into_iter()
            .map(|p| [p[0], p[1], p[2] + 25.0])
            .collect();
        assert!(trail.retarget(moved));
        assert_eq!(trail.laid, 0, "laying restarts from the player's feet");
    }

    #[test]
    fn a_shorter_or_longer_route_is_a_new_route() {
        let mut trail = Trail::default();
        trail.retarget(route(8));
        assert!(trail.retarget(route(5)));
    }

    #[test]
    fn markers_are_laid_a_few_at_a_time_from_the_players_feet_outwards() {
        let mut trail = Trail::default();
        trail.retarget(route(7));
        assert_eq!(trail.batch_bounds(3), (0, 3));
        trail.laid = 3;
        assert_eq!(trail.batch_bounds(3), (3, 6));
        trail.laid = 6;
        assert_eq!(trail.batch_bounds(3), (6, 7));
        trail.laid = 7;
        assert!(trail.finished());
        assert_eq!(trail.batch_bounds(3), (7, 7));
    }

    #[test]
    fn markers_before_the_nearest_one_count_as_behind_you() {
        let mut trail = Trail::default();
        trail.retarget(route(10));
        for index in 0..10 {
            trail.placed.push(Placed {
                at: [index as f32 * 4.0, 0.0, 0.0],
                #[cfg(windows)]
                handle: None,
            });
        }
        // Standing at the 5th marker, keeping nothing behind.
        assert_eq!(trail.stale_prefix([20.0, 0.0, 0.0], 0.0), 5);
    }

    #[test]
    fn a_few_markers_are_kept_behind_so_the_trail_does_not_end_at_your_feet() {
        let mut trail = Trail::default();
        trail.retarget(route(10));
        for index in 0..10 {
            trail.placed.push(Placed {
                at: [index as f32 * 4.0, 0.0, 0.0],
                #[cfg(windows)]
                handle: None,
            });
        }
        // 8 m of keep-behind at 4 m spacing is two markers, so 5 - 2 = 3 go.
        assert_eq!(trail.stale_prefix([20.0, 0.0, 0.0], 8.0), 3);
    }

    #[test]
    fn a_route_that_doubles_back_does_not_lose_its_far_end() {
        let mut trail = Trail::default();
        // Out along X, then back to near the start: the last marker is closest to the player.
        let spiral = [
            [0.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [8.0, 0.0, 0.0],
            [8.0, -4.0, 4.0],
            [1.0, -8.0, 1.0],
        ];
        trail.retarget(spiral.to_vec());
        for at in spiral {
            trail.placed.push(Placed {
                at,
                #[cfg(windows)]
                handle: None,
            });
        }
        // The player is at the start. The nearest marker is index 0, so nothing is behind.
        assert_eq!(trail.stale_prefix([0.0, 0.0, 0.0], 0.0), 0);
        assert_eq!(trail.placed_count(), 5, "the descent survives");
    }

    #[test]
    fn a_trail_with_nothing_placed_has_nothing_behind_you() {
        let trail = Trail::default();
        assert_eq!(trail.stale_prefix([0.0, 0.0, 0.0], 4.0), 0);
        assert_eq!(trail.placed_count(), 0);
    }

    #[test]
    fn an_empty_route_is_finished_immediately() {
        let trail = Trail::default();
        assert!(trail.finished());
        assert_eq!(trail.batch_bounds(4), (0, 0));
    }
}
