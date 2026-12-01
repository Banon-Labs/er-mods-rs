//! The order release happens in, as a state machine that cannot be run out of order or stopped
//! half way.
//!
//! Release runs from the hotkey, the creature dying, and `DLL_PROCESS_DETACH`; the order lives in
//! [`Step`]'s discriminants so no path can reorder it, and a failing step never stops the run
//! (a half release leaves the creature dispatching through a page we free).

// Pure state handling, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

/// One step of a release. The discriminants are the order; `Step::ALL` is the sequence and the
/// tests assert it is sorted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Step {
    /// Give the HP / FP / stamina bars back. First: the retarget post-pass reads the creature's
    /// `CSChrDataModule` every frame, and every later step reads through the creature or stops it
    /// resolving.
    StopHudRetarget = 0,
    /// Stop the per-frame co-location before the player is moved.
    StopColocating = 1,
    /// Put the player on the resolved ground point (the creature's last grounded position if it
    /// died airborne) and pin their fall bookkeeping to it.
    MovePlayer = 2,
    /// Invincibility off, alpha opaque, `debugFlags` cleared, body scale restored.
    ///
    /// After [`Self::MovePlayer`]: invincibility is what stops `CSChrFallModule::Update` charging
    /// `lastGroundedPosition.y - position.y` (see [`crate::possess::fall`]), so the body is placed
    /// and pinned while still immune. Both abnormal releases in the reference log reported
    /// `FAILED=[restore-body move-player restore-manipulator-vtable]` under the old order.
    RestoreBody = 3,
    /// Put `ChrExFollowCam+0x468` back and stop serving this mod's `LockCamParam` copy (no row was
    /// written). Before the camera is handed back, so at most one frame shows the mismatch.
    RestoreCameraSize = 4,
    /// Clear `WorldChrManDbg+0xb8`. Camera and lock-on return to the real player.
    ClearCameraOverride = 5,
    /// Put the creature's own vtable pointer back. The page holding the patched copy is freed when
    /// the `Thunk` drops.
    RestoreManipulatorVtable = 6,
    /// Hand a creature this mod spawned back to the game; a no-op for a map-placed one.
    ///
    /// After [`Self::RestoreManipulatorVtable`]: `WorldChrManImp::RemoveChrIns` passes the
    /// character to `CSDelayDeleteMan`, whose eventual destruction dispatches through the
    /// manipulator's vtable.
    DespawnCreature = 7,
    /// Whatever was holding the save off, released. Last: `PlayerIns::UpdateSafePosition` and
    /// `UpdateBlockPosition` write the save's respawn fields the instant the gate opens.
    LiftSaveSuppression = 8,
}

impl Step {
    /// The release, in order.
    pub(crate) const ALL: [Self; 9] = [
        Self::StopHudRetarget,
        Self::StopColocating,
        Self::MovePlayer,
        Self::RestoreBody,
        Self::RestoreCameraSize,
        Self::ClearCameraOverride,
        Self::RestoreManipulatorVtable,
        Self::DespawnCreature,
        Self::LiftSaveSuppression,
    ];

    /// For the log line.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::StopHudRetarget => "stop-hud-retarget",
            Self::StopColocating => "stop-colocating",
            Self::MovePlayer => "move-player",
            Self::RestoreBody => "restore-body",
            Self::RestoreCameraSize => "restore-camera-size",
            Self::ClearCameraOverride => "clear-camera-override",
            Self::RestoreManipulatorVtable => "restore-manipulator-vtable",
            Self::DespawnCreature => "despawn-creature",
            Self::LiftSaveSuppression => "lift-save-suppression",
        }
    }

    /// Is this a step whose failure leaves the game in a state that will crash later?
    ///
    /// Only `RestoreManipulatorVtable`. A failed `DespawnCreature` leaves a live NPC until the next
    /// map load, which is survivable; it gets a [`Self::failure_note`] instead.
    pub(crate) const fn is_critical(self) -> bool {
        matches!(self, Self::RestoreManipulatorVtable)
    }

    /// What the log says when this step fails, for consequences far from the cause; `None` when
    /// the name says it.
    pub(crate) const fn failure_note(self) -> Option<&'static str> {
        match self {
            Self::RestoreManipulatorVtable => {
                Some("ChrCtrl+0x3b0 IS STILL ARMED; ChrCtrl::Unref will DLPanic")
            }
            Self::DespawnCreature => Some(
                "the creature this mod created is STILL IN THE WORLD and nothing else will remove \
                 it; it holds one of the fourteen buddy roster slots until the next map load",
            ),
            _ => None,
        }
    }
}

/// Why a release was asked for, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The possess hotkey, pressed again.
    Hotkey,
    /// The possessed creature died. `[target].release_on_death`.
    CreatureDied,
    /// The possessed creature stopped being readable -- despawned, unloaded, or the pointer chain
    /// stopped resolving.
    CreatureGone,
    /// A spawned creature never became drivable inside `[spawn].readiness_ms`; unlike
    /// [`Self::CreatureGone`], it is still there and still ours to remove.
    SpawnTimedOut,
    /// `DLL_PROCESS_DETACH`, or the shell shutting down.
    Shutdown,
}

impl Reason {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Hotkey => "hotkey",
            Self::CreatureDied => "creature-died",
            Self::CreatureGone => "creature-gone",
            Self::SpawnTimedOut => "spawn-timed-out",
            Self::Shutdown => "shutdown",
        }
    }
}

/// A release in progress: runs [`Step::ALL`] in order, records what failed, and never stops early.
#[derive(Clone, Debug)]
pub(crate) struct Teardown {
    reason: Reason,
    done: Vec<Step>,
    failed: Vec<Step>,
}

impl Teardown {
    pub(crate) const fn new(reason: Reason) -> Self {
        Self {
            reason,
            done: Vec::new(),
            failed: Vec::new(),
        }
    }

    /// Run the whole release. `step` performs one step and answers whether it worked.
    ///
    /// Every step is attempted, in order, whatever the ones before it answered.
    pub(crate) fn run(&mut self, mut step: impl FnMut(Step) -> bool) {
        for one in Step::ALL {
            if step(one) {
                self.done.push(one);
            } else {
                self.failed.push(one);
            }
        }
    }

    /// Did every step work?
    fn is_clean(&self) -> bool {
        self.failed.is_empty()
    }

    /// Did a step whose failure arms a later crash fail?
    pub(crate) fn has_critical_failure(&self) -> bool {
        self.failed.iter().copied().any(Step::is_critical)
    }

    /// `release: reason=hotkey steps=9/9 ok` -- or the same line naming what did not work.
    pub(crate) fn line(&self) -> String {
        let mut line = format!(
            "release: reason={} steps={}/{}",
            self.reason.name(),
            self.done.len(),
            Step::ALL.len()
        );
        if self.is_clean() {
            line.push_str(" ok");
            return line;
        }
        line.push_str(" FAILED=[");
        for (index, failure) in self.failed.iter().enumerate() {
            if index > 0 {
                line.push(' ');
            }
            line.push_str(failure.name());
        }
        line.push(']');
        for failure in &self.failed {
            if let Some(note) = failure.failure_note() {
                line.push_str(" -- ");
                line.push_str(note);
            }
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order is the discriminants, and the list is sorted.
    #[test]
    fn the_steps_are_in_the_order_they_must_happen() {
        let mut sorted = Step::ALL;
        sorted.sort_unstable();
        assert_eq!(sorted, Step::ALL);
        assert_eq!(Step::ALL[0], Step::StopHudRetarget);
        assert_eq!(*Step::ALL.last().unwrap(), Step::LiftSaveSuppression);
    }

    /// The orderings with a consequence, as relations rather than indices.
    #[test]
    fn the_player_moves_before_the_camera_is_released_and_the_save_is_last() {
        assert!(
            Step::MovePlayer < Step::ClearCameraOverride,
            "clearing the camera first shows a frame of the abandoned body"
        );
        assert!(
            Step::StopColocating < Step::MovePlayer,
            "co-location still running would put the player back on the creature"
        );
        assert!(
            Step::RestoreCameraSize < Step::ClearCameraOverride,
            "handing the camera back first shows a frame of the player framed for a dragon"
        );
        assert!(
            Step::MovePlayer < Step::RestoreCameraSize,
            "the creature's framing is still the right one until the player has been moved"
        );
        // See `Step::RestoreBody`.
        assert!(
            Step::MovePlayer < Step::RestoreBody,
            "a body made mortal before it is placed is charged for wherever the world left it"
        );
        for step in Step::ALL {
            if step != Step::LiftSaveSuppression {
                assert!(
                    step < Step::LiftSaveSuppression,
                    "{} must precede the save gate opening",
                    step.name()
                );
            }
        }
    }

    /// The HUD goes back first.
    #[test]
    fn the_hud_is_handed_back_before_anything_else_touches_the_creature() {
        for step in Step::ALL {
            if step != Step::StopHudRetarget {
                assert!(
                    Step::StopHudRetarget < step,
                    "{} must not precede the HUD hand-back",
                    step.name()
                );
            }
        }
    }

    /// A clean run does every step once, in order.
    #[test]
    fn a_clean_run_performs_every_step_in_order() {
        let mut seen = Vec::new();
        let mut teardown = Teardown::new(Reason::Hotkey);
        teardown.run(|step| {
            seen.push(step);
            true
        });
        assert_eq!(seen, Step::ALL.to_vec());
        assert!(teardown.is_clean());
        assert!(!teardown.has_critical_failure());
        assert_eq!(teardown.line(), "release: reason=hotkey steps=9/9 ok");
    }

    /// Despawn follows the vtable restore; see `Step::DespawnCreature`.
    #[test]
    fn the_creature_is_despawned_only_after_its_override_slot_has_been_cleared() {
        assert!(
            Step::RestoreManipulatorVtable < Step::DespawnCreature,
            "RemoveChrIns before the override clear is a delayed DLPanic in ChrCtrl::Unref"
        );
        let clear = Step::ALL
            .iter()
            .position(|step| *step == Step::RestoreManipulatorVtable)
            .expect("present");
        let despawn = Step::ALL
            .iter()
            .position(|step| *step == Step::DespawnCreature)
            .expect("present");
        assert!(clear < despawn);
    }

    /// A failed despawn names the orphan and is not reported as a crash.
    #[test]
    fn a_failed_despawn_names_the_orphan_and_is_not_reported_as_a_crash() {
        let mut teardown = Teardown::new(Reason::Hotkey);
        teardown.run(|step| step != Step::DespawnCreature);
        assert!(
            !teardown.has_critical_failure(),
            "an orphan is not a DLPanic"
        );
        let line = teardown.line();
        assert!(line.contains("despawn-creature"), "{line}");
        assert!(line.contains("STILL IN THE WORLD"), "{line}");
        assert!(!line.contains("DLPanic"), "{line}");
    }

    /// A failing step does not stop the run.
    #[test]
    fn a_failing_step_does_not_stop_the_ones_after_it() {
        let mut seen = Vec::new();
        let mut teardown = Teardown::new(Reason::CreatureDied);
        teardown.run(|step| {
            seen.push(step);
            // Everything before the override clear fails.
            step >= Step::RestoreManipulatorVtable
        });
        assert_eq!(seen, Step::ALL.to_vec(), "every step was still attempted");
        assert!(!teardown.is_clean());
        assert!(
            !teardown.has_critical_failure(),
            "the one that matters did run"
        );
        let line = teardown.line();
        assert!(line.contains("reason=creature-died"), "{line}");
        assert!(line.contains("steps=3/9"), "{line}");
        assert!(line.contains("restore-body"), "{line}");
        assert!(!line.contains("DLPanic"), "{line}");
    }

    /// Exactly one step is critical, and its failure says so.
    #[test]
    fn only_the_override_clear_is_critical_and_it_says_so_when_it_fails() {
        for step in Step::ALL {
            assert_eq!(
                step.is_critical(),
                step == Step::RestoreManipulatorVtable,
                "{}",
                step.name()
            );
        }
        let mut teardown = Teardown::new(Reason::Shutdown);
        teardown.run(|step| step != Step::RestoreManipulatorVtable);
        assert!(teardown.has_critical_failure());
        let line = teardown.line();
        assert!(line.contains("ChrCtrl+0x3b0 IS STILL ARMED"), "{line}");
        assert!(line.contains("DLPanic"), "{line}");
        assert!(line.contains("steps=8/9"), "{line}");
    }

    #[test]
    fn every_reason_has_its_own_name() {
        let names: Vec<&str> = [
            Reason::Hotkey,
            Reason::CreatureDied,
            Reason::CreatureGone,
            Reason::SpawnTimedOut,
            Reason::Shutdown,
        ]
        .into_iter()
        .map(Reason::name)
        .collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{names:?}");
    }
}
