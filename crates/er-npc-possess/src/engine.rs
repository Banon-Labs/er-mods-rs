//! The seam between [`crate::possess::NpcPossessionEngine`] (installed at attach) and everything
//! above it.
//!
//! * The frame task (`crate::tick`) calls [`on_hotkey_edge`] once per rising edge of the possess
//!   hotkey, and [`tick_engine`] every frame (which also reconciles the toggle with an engine that
//!   let go on its own).
//! * `install` calls [`install_engine`] once; `DllMain` calls [`shutdown_engine`] on
//!   `DLL_PROCESS_DETACH`.
//! * Nothing calls [`PossessionEngine`] directly: "the key was pressed" and "something is
//!   possessed" are different facts, kept apart by the state machine.
//!
//! The engine, not the file poller, decides when a config reload may land ([`accepts_reload`]),
//! since only it knows whether the body is neutral.

// Pure state handling, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::Mutex;

use crate::settings::{ButtonSettings, MappingSettings, TargetSettings};

/// Everything an engine needs to start a possession, snapshotted when the key was pressed so the
/// log line describes what the engine was handed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PossessionRequest {
    /// The `[target]` table in force -- which is not necessarily the one on disk. See
    /// `crate::config::PossessConfig::adopt_staged_target`.
    pub(crate) target: TargetSettings,
    pub(crate) mapping: MappingSettings,
    /// Which bucket each of the four fixed inputs draws from.
    pub(crate) buttons: ButtonSettings,
}

impl PossessionRequest {
    pub(crate) fn summary(&self) -> String {
        format!(
            "target[{}] mapping[{}] buttons[{}]",
            self.target.summary(),
            self.mapping.summary(),
            self.buttons.summary()
        )
    }
}

/// What an engine did with a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PossessionOutcome {
    /// The engine took it. The state machine advances.
    Accepted,
    /// The engine looked and declined -- no valid target, the player is in a cutscene, the
    /// character is already possessed by something else. Carries the reason for the log line.
    Refused(String),
    /// There is no engine.
    NoEngine,
}

impl PossessionOutcome {
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Accepted => "accepted".to_owned(),
            Self::Refused(reason) => format!("refused({reason})"),
            Self::NoEngine => "no-engine".to_owned(),
        }
    }
}

/// The possession engine. Implement this in a later layer and hand it to [`install_engine`].
pub(crate) trait PossessionEngine: Send {
    /// Take control of the character the request selects.
    fn possess(&mut self, request: &PossessionRequest) -> PossessionOutcome;

    /// Give it back, whatever state it is in. Must be safe to call when nothing is possessed.
    fn release(&mut self) -> PossessionOutcome;

    /// May a config reload be consumed on this frame?
    ///
    /// `false` while an animation is playing. Defaults to `true`, so an engine that forgot to
    /// override it does not freeze the config.
    fn accepts_reload(&self) -> bool {
        true
    }

    /// One frame, from the FrameBegin task, whether or not anything is possessed.
    fn tick(&mut self) {}

    /// Is a possession in flight right now? Unlike [`Possession::state`], it goes false when the
    /// engine lets go on its own (death, despawn); [`tick_engine`] reconciles the two.
    fn is_active(&self) -> bool {
        false
    }

    /// The process is going away: release whatever is held, now (not a player action, and the
    /// creature must not be left pointing into this DLL).
    fn shutdown(&mut self) {
        let _ = self.release();
    }
}

/// The engine in force until one is installed: it refuses everything with `NoEngine`.
struct NullEngine;

impl PossessionEngine for NullEngine {
    fn possess(&mut self, _request: &PossessionRequest) -> PossessionOutcome {
        PossessionOutcome::NoEngine
    }

    fn release(&mut self) -> PossessionOutcome {
        PossessionOutcome::NoEngine
    }
}

/// Where the possession is, as far as this crate knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PossessionState {
    /// Nobody is possessed and nothing has been asked for.
    #[default]
    Idle,
    /// The player pressed the key and no engine took it; distinct from `Active` in the log.
    Requested,
    /// An engine accepted. Only reachable once one is installed.
    Active,
}

impl PossessionState {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Requested => "requested",
            Self::Active => "active",
        }
    }

    /// Is the player trying to be somebody else right now?
    const fn engaged(self) -> bool {
        matches!(self, Self::Requested | Self::Active)
    }
}

/// One press, and what it did. This is the structured log line's whole content.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HotkeyReport {
    pub(crate) source: &'static str,
    pub(crate) from: PossessionState,
    pub(crate) to: PossessionState,
    pub(crate) outcome: PossessionOutcome,
    pub(crate) request: PossessionRequest,
}

impl HotkeyReport {
    /// `key=... source=... state=idle->requested outcome=no-engine target[...] mapping[...]`
    pub(crate) fn line(&self, binding: &str) -> String {
        format!(
            "possess-hotkey: key={binding} source={} state={}->{} outcome={} {}",
            self.source,
            self.from.name(),
            self.to.name(),
            self.outcome.describe(),
            self.request.summary()
        )
    }
}

/// The toggle, independent of any engine so it can be driven from a host test.
#[derive(Debug, Default)]
pub(crate) struct Possession {
    state: PossessionState,
    presses: u64,
}

impl Possession {
    pub(crate) const fn state(&self) -> PossessionState {
        self.state
    }

    pub(crate) const fn presses(&self) -> u64 {
        self.presses
    }

    /// One rising edge of the hotkey. Possess when idle, release when not.
    ///
    /// A refusal leaves the state alone, so the next press is not a phantom release. `NoEngine`
    /// moves to `Requested`.
    pub(crate) fn on_hotkey(
        &mut self,
        engine: &mut dyn PossessionEngine,
        source: &'static str,
        request: PossessionRequest,
    ) -> HotkeyReport {
        self.presses = self.presses.saturating_add(1);
        let from = self.state;
        let outcome = if from.engaged() {
            engine.release()
        } else {
            engine.possess(&request)
        };
        self.state = match (from, &outcome) {
            (PossessionState::Idle, PossessionOutcome::Accepted) => PossessionState::Active,
            (PossessionState::Idle, PossessionOutcome::NoEngine) => PossessionState::Requested,
            (PossessionState::Idle, PossessionOutcome::Refused(_)) => PossessionState::Idle,
            // Releasing always returns to idle, even on a refusal, so the player can get out.
            (_, _) => PossessionState::Idle,
        };
        HotkeyReport {
            source,
            from,
            to: self.state,
            outcome,
            request,
        }
    }
}

/// The installed engine, or `None` for layer 1's [`NullEngine`].
///
/// Read only from the FrameBegin task, so a `Mutex` is fine.
static ENGINE: Mutex<Option<Box<dyn PossessionEngine>>> = Mutex::new(None);

/// The global toggle the frame task drives.
static POSSESSION: Mutex<Possession> = Mutex::new(Possession {
    state: PossessionState::Idle,
    presses: 0,
});

/// Plug the possession engine in, once, before the first frame task tick. Returns `false` (and
/// drops the new one) if an engine was already installed.
pub(crate) fn install_engine(engine: Box<dyn PossessionEngine>) -> bool {
    let mut slot = lock(&ENGINE);
    if slot.is_some() {
        return false;
    }
    *slot = Some(engine);
    true
}

/// Is an engine installed? For the status line.
pub(crate) fn engine_installed() -> bool {
    lock(&ENGINE).is_some()
}

/// May a config reload be consumed right now? See the module docs.
pub(crate) fn accepts_reload() -> bool {
    lock(&ENGINE)
        .as_ref()
        .is_none_or(|engine| engine.accepts_reload())
}

/// Drive one hotkey press. Called by the frame task; see the module docs.
pub(crate) fn on_hotkey_edge(source: &'static str, request: PossessionRequest) -> HotkeyReport {
    let mut engine = lock(&ENGINE);
    let mut possession = lock(&POSSESSION);
    match engine.as_deref_mut() {
        Some(engine) => possession.on_hotkey(engine, source, request),
        None => possession.on_hotkey(&mut NullEngine, source, request),
    }
}

/// One frame: drives the engine and resets `Active` to `Idle` when it let go on its own.
pub(crate) fn tick_engine() {
    let mut engine = lock(&ENGINE);
    let Some(engine) = engine.as_deref_mut() else {
        return;
    };
    engine.tick();
    if engine.is_active() {
        return;
    }
    let mut possession = lock(&POSSESSION);
    if possession.state == PossessionState::Active {
        possession.state = PossessionState::Idle;
    }
}

/// Release whatever is held, because the process is going away.
pub(crate) fn shutdown_engine() {
    if let Some(engine) = lock(&ENGINE).as_deref_mut() {
        engine.shutdown();
    }
    lock(&POSSESSION).state = PossessionState::Idle;
}

/// The state and press count, for the status line.
pub(crate) fn snapshot() -> (PossessionState, u64) {
    let possession = lock(&POSSESSION);
    (possession.state(), possession.presses())
}

/// A poisoned lock still holds a valid state.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> PossessionRequest {
        PossessionRequest {
            target: TargetSettings::default(),
            mapping: MappingSettings::default(),
            buttons: ButtonSettings::default(),
        }
    }

    /// A fake engine, so the state machine is provable without a game.
    struct FakeEngine {
        answer: PossessionOutcome,
        neutral: bool,
        possessed: u32,
        released: u32,
    }

    impl FakeEngine {
        fn accepting() -> Self {
            Self {
                answer: PossessionOutcome::Accepted,
                neutral: true,
                possessed: 0,
                released: 0,
            }
        }
    }

    impl PossessionEngine for FakeEngine {
        fn possess(&mut self, _request: &PossessionRequest) -> PossessionOutcome {
            self.possessed += 1;
            self.answer.clone()
        }

        fn release(&mut self) -> PossessionOutcome {
            self.released += 1;
            PossessionOutcome::Accepted
        }

        fn accepts_reload(&self) -> bool {
            self.neutral
        }
    }

    /// With no engine, the press is seen, the state flips, and the report says `no-engine`.
    #[test]
    fn with_no_engine_a_press_flips_to_requested_and_says_no_engine() {
        let mut possession = Possession::default();
        let report = possession.on_hotkey(&mut NullEngine, "keyboard", request());
        assert_eq!(report.from, PossessionState::Idle);
        assert_eq!(report.to, PossessionState::Requested);
        assert_eq!(report.outcome, PossessionOutcome::NoEngine);
        assert_eq!(possession.state(), PossessionState::Requested);
        assert_eq!(possession.presses(), 1);

        let report = possession.on_hotkey(&mut NullEngine, "keyboard", request());
        assert_eq!(report.from, PossessionState::Requested);
        assert_eq!(report.to, PossessionState::Idle);
        assert_eq!(possession.presses(), 2);
    }

    #[test]
    fn an_accepting_engine_reaches_active_and_releases_back_to_idle() {
        let mut engine = FakeEngine::accepting();
        let mut possession = Possession::default();
        assert_eq!(
            possession.on_hotkey(&mut engine, "gamepad", request()).to,
            PossessionState::Active
        );
        assert_eq!(
            possession.on_hotkey(&mut engine, "gamepad", request()).to,
            PossessionState::Idle
        );
        assert_eq!(engine.possessed, 1);
        assert_eq!(engine.released, 1);
    }

    /// A refusal leaves the state where it was.
    #[test]
    fn a_refusal_leaves_the_state_where_it_was() {
        let mut engine = FakeEngine {
            answer: PossessionOutcome::Refused("no target".to_owned()),
            ..FakeEngine::accepting()
        };
        let mut possession = Possession::default();
        let report = possession.on_hotkey(&mut engine, "keyboard", request());
        assert_eq!(report.to, PossessionState::Idle);
        assert_eq!(
            report.outcome,
            PossessionOutcome::Refused("no target".to_owned())
        );
        assert_eq!(possession.state(), PossessionState::Idle);

        // The very next press must still be a possess attempt, not a release.
        possession.on_hotkey(&mut engine, "keyboard", request());
        assert_eq!(engine.possessed, 2);
        assert_eq!(engine.released, 0);
    }

    /// The reload gate: an engine mid-animation says no.
    #[test]
    fn the_reload_gate_defaults_to_open_and_an_engine_can_close_it() {
        assert!(NullEngine.accepts_reload());
        let mut engine = FakeEngine::accepting();
        assert!(engine.accepts_reload());
        engine.neutral = false;
        assert!(!engine.accepts_reload());
        assert!(accepts_reload());
        assert!(!engine_installed());
    }

    /// The log line names the binding, device, state move, outcome and request.
    #[test]
    fn the_report_line_names_the_binding_the_move_and_the_request() {
        let mut possession = Possession::default();
        let report = possession.on_hotkey(&mut NullEngine, "keyboard", request());
        let line = report.line("F9");
        for fragment in [
            "key=F9",
            "source=keyboard",
            "state=idle->requested",
            "outcome=no-engine",
            "mode=lock_on",
            "model=context",
        ] {
            assert!(line.contains(fragment), "{fragment} missing from {line}");
        }
    }

    #[test]
    fn a_second_engine_is_refused_rather_than_installed_over_the_first() {
        // Its own slot, independent of other tests.
        let slot: Mutex<Option<Box<dyn PossessionEngine>>> = Mutex::new(None);
        let install = |engine: Box<dyn PossessionEngine>| {
            let mut guard = lock(&slot);
            if guard.is_some() {
                return false;
            }
            *guard = Some(engine);
            true
        };
        assert!(install(Box::new(FakeEngine::accepting())));
        assert!(!install(Box::new(FakeEngine::accepting())));
    }

    /// An engine that let go on its own is reconciled with the toggle.
    #[test]
    fn an_engine_that_lets_go_on_its_own_is_reconciled_with_the_toggle() {
        struct SelfReleasing {
            live: bool,
        }
        impl PossessionEngine for SelfReleasing {
            fn possess(&mut self, _request: &PossessionRequest) -> PossessionOutcome {
                self.live = true;
                PossessionOutcome::Accepted
            }
            fn release(&mut self) -> PossessionOutcome {
                self.live = false;
                PossessionOutcome::Accepted
            }
            fn tick(&mut self) {
                // The creature died.
                self.live = false;
            }
            fn is_active(&self) -> bool {
                self.live
            }
        }
        let mut engine = SelfReleasing { live: false };
        let mut possession = Possession::default();
        assert_eq!(
            possession.on_hotkey(&mut engine, "keyboard", request()).to,
            PossessionState::Active
        );
        // One frame, and the engine has let go.
        engine.tick();
        assert!(!engine.is_active());
        // This is what `tick_engine` does with that fact.
        if !engine.is_active() && possession.state == PossessionState::Active {
            possession.state = PossessionState::Idle;
        }
        assert_eq!(possession.state(), PossessionState::Idle);
        possession.on_hotkey(&mut engine, "keyboard", request());
        assert!(engine.is_active());
    }

    /// The default `shutdown` releases.
    #[test]
    fn the_default_shutdown_releases() {
        let mut engine = FakeEngine::accepting();
        engine.shutdown();
        assert_eq!(engine.released, 1);
        NullEngine.tick();
        assert!(!NullEngine.is_active());
    }

    #[test]
    fn outcomes_describe_themselves_for_the_log() {
        assert_eq!(PossessionOutcome::Accepted.describe(), "accepted");
        assert_eq!(PossessionOutcome::NoEngine.describe(), "no-engine");
        assert_eq!(
            PossessionOutcome::Refused("cutscene".to_owned()).describe(),
            "refused(cutscene)"
        );
    }
}
