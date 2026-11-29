//! The engine itself: what possession start, each frame, and release do. Windows-only; the
//! host-testable parts (offsets, thunk emitter, teardown order, movement math) are siblings. See
//! [`crate::possess`].

use er_game_base::game_build::{describe_build, game_file_version};

use crate::camera;
use crate::engine::{PossessionEngine, PossessionOutcome, PossessionRequest};
use crate::hud;
use crate::input::FaceEdges;
use crate::log::possess_log;
use crate::moveset::banner;
use crate::moveset::chain::{Availability, Held, Playing, Reading, Source};
use crate::moveset::dispatch::{
    Context, Dispatcher, Hand, Input, Locomotion, NoMove, PageTurn, Press, Released,
};
use crate::moveset::table::{self, Denial};
use crate::moveset::watchdog::{Sample, Verdict, Watchdog};
use crate::moveset::{derived, table as moveset_table};
use crate::possess::game::{self, AnimFrame, Chr};
use crate::possess::layout::chr_ins;
use crate::possess::teardown::{Reason, Step, Teardown};
use crate::possess::thunk::Thunk;
use crate::possess::{body_size, fall, intent, layout, netdamage};
use crate::settings::{Bucket, TargetMode};
use crate::spawn::game as spawn_game;
use crate::spawn::placement;
use crate::spawn::readiness::{Gate, Poll, Readiness};
use crate::spawn::request::SpawnSpec;

/// The player's own body alpha while somebody else is being worn, and back.
const ALPHA_INVISIBLE: f32 = 0.0;
const ALPHA_OPAQUE: f32 = 1.0;

/// The animation the watchdog fires to get a stuck creature back to neutral: `W_Event0000` ->
/// `a000_000000`, the base idle at the bottom of the 0-999 idle band every creature has.
const IDLE_ANIMATION: i32 = 0;

/// The body's render scale while somebody else is being worn, and what it was before. `None` on
/// a [`Possessing`] means the body was left at its own size; see [`body_size`].
#[derive(Clone, Copy)]
struct BodyScale {
    /// What `ChrCtrl+0x2d4..0x2dc` held before, restored verbatim (another mod may have scaled it).
    original: [f32; 3],
    /// The same vector with `Y` multiplied.
    worn: [f32; 3],
}

/// A creature this mod created, so the teardown knows there is something to give back. `None` on
/// a `Possessing` means the map placed the character.
#[derive(Clone, Copy)]
struct SpawnedBody {
    spawned: spawn_game::Spawned,
    /// `[spawn].despawn_on_release`.
    despawn_on_release: bool,
}

/// A spawn that has happened and is not yet drivable: no thunk, camera override or neutered body
/// yet.
struct Pending {
    spawned: spawn_game::Spawned,
    player: Chr,
    /// Replayed into [`NpcPossessionEngine::enter`] once ready.
    request: PossessionRequest,
    readiness: Readiness,
    /// `layout::ene_dat_cap_offsets` for the running build. `None` makes the asset gate
    /// undecidable, which the readiness machine skips.
    caps: Option<(usize, usize)>,
    /// The fallback placement, at the configured distance from the player's position at spawn.
    /// The real one is recomputed from [`Self::place_from`] and [`Self::configured_distance_m`]
    /// once the creature's capsule reads.
    place_at: [f32; 3],
    /// The player's position at the press.
    place_from: [f32; 3],
    /// `[spawn].distance_m`, a floor; see [`crate::spawn::placement`].
    configured_distance_m: f32,
    place_yaw: f32,
    started: std::time::Instant,
    /// The last gate logged, so progress is logged on change.
    reported: Option<Gate>,
    despawn_on_release: bool,
    chr_id: u32,
}

/// One possession in flight.
struct Possessing {
    creature: Chr,
    player: Chr,
    /// Set only when this mod created the creature; see [`SpawnedBody`].
    spawned: Option<SpawnedBody>,
    /// The lock-on anchor; see [`BodyScale`] and [`body_size`].
    body_scale: Option<BodyScale>,
    /// Its page is freed on drop, so teardown drops it only after
    /// [`Step::RestoreManipulatorVtable`] has run.
    thunk: Thunk,
    /// `ChrIns.debugFlags` for the running build; `None` skips the no-attack neuter.
    debug_flags_offset: Option<usize>,
    release_on_death: bool,
    /// The creature's position, cached every frame while it is alive:
    /// `WorldChrManImp::RemoveChrIns` nulls the camera override during removal, so a late read of
    /// the corpse is a use-after-free race.
    last_position: [f32; 3],
    /// Likewise, and the fallback when the creature dies airborne.
    last_grounded: Option<[f32; 3]>,
    /// The frame the movement telemetry line was last written. A frame count because the
    /// no-timeouts gate bans wall-clock `elapsed()` control flow.
    last_movement_log: Option<u64>,
    /// Was the creature on solid ground at the last good read?
    last_on_ground: bool,
    frames: u64,
    /// `None` when this creature is not in the shipped table (20 of the 408 creatures the generator
    /// looked at have nothing fireable).
    moveset: Option<Dispatcher>,
    /// Rising-edge detector for the four face inputs.
    face: FaceEdges,
    /// The two attack-set page keys; see [`crate::input::read_page_inputs`].
    pages: FaceEdges,
    /// The camera, sized to this creature; also carries the reason when nothing was adapted.
    camera: camera::Session,
    watchdog: Watchdog,
    /// Milliseconds since the possession started, for the combo window and the watchdog.
    elapsed_ms: u64,
    started: std::time::Instant,
    /// `NpcParam` id / 10000 (`4500` for a Flying Dragon), captured at start.
    chr_id: u32,
    /// Whether a "this button has nothing to fire" line has been logged, per input. The log opens
    /// the file per line, so these once-per-possession lines are latched.
    reported_dead_input: [bool; 4],
    /// The last availability state reported, so the log carries one line per change.
    reported_availability: Option<(Availability, Source)>,
    reported_movement_fire: bool,
    /// Has the "your press is waiting rather than cancelling" line been logged?
    reported_buffered_press: bool,
    /// Whether the "this hand has one page" line has been logged, per hand.
    reported_one_page: [bool; 2],
    /// The creature's team before it was worn; `None` means the byte did not read and nothing was
    /// written. See [`game::Chr::set_team_type`].
    original_team: Option<u8>,
    /// The frame the aim telemetry line was last written; not gated on an input, since aiming is
    /// done standing still.
    last_aim_log: Option<u64>,
    /// Who else is in the session and whether their HP moves; see [`netdamage`].
    net: netdamage::Ledger,
}

impl Possessing {
    /// Where the player should be standing once this is over: the last position if the creature
    /// was on solid ground, else its `lastGroundedPosition`. No sphere cast, which would need a game
    /// address.
    fn release_point(&self) -> [f32; 3] {
        if self.last_on_ground {
            return self.last_position;
        }
        self.last_grounded.unwrap_or(self.last_position)
    }
}

/// The real engine. One possession at a time, by construction.
#[derive(Default)]
pub(crate) struct NpcPossessionEngine {
    active: Option<Possessing>,
    /// A spawn waiting to become drivable. Mutually exclusive with [`Self::active`].
    pending: Option<Pending>,
}

impl NpcPossessionEngine {
    pub(crate) const fn new() -> Self {
        Self {
            active: None,
            pending: None,
        }
    }

    /// Everything that has to be true of the player's body while somebody else is being worn.
    ///
    /// Re-applied every frame: the alpha has an engine-driven decay modifier, the mute is cleared
    /// by four (re)spawn/teleport paths, `debugFlags` is cheaper to write than to check, and
    /// `lastGroundedPosition` must track the body.
    ///
    /// `layout::chr_ins::INVINCIBLE` holds on 1.17: `ChrIns::IsImmuneToAttack` at 1.17
    /// `0x1403f3dc0` is `TESTB $0x10,0x1c5(%r9)`, as 1.16.2 at `0x1403f3c76`, and `+0x1c5` is below
    /// the `+0x3b8` insertion. It also gates fall damage (1.16.2 `FUN_14044e730` at `0x14044e866`;
    /// see [`crate::possess::fall`]), so the `lastGroundedPosition` pin, clamped to the body's own
    /// height, matters for the frames after release.
    ///
    /// The bit is also why the possessed creature's grabs never land, kept deliberately: every
    /// route into a throw is behind `IsImmuneToAttack`, and the only legal victim for 189 of the
    /// 190 creature `ThrowParam` rows is the player's own body. Dropping the bit for a grab window
    /// makes the body damageable by everything (teardown does not model the player dying; it
    /// watches the creature). The predicate has no per-attacker exemption, and the one throw entry
    /// that skips it (`RequestThrow_AllChr`, from `ChrCtrl` for a non-default manipulator) builds
    /// its `ThrowData` with `throwTypeId` zero, matching only backstab/riposte rows. Co-location
    /// refuses it independently: the attacker-to-defender vector `ThrowPoseChecks` builds is ~zero,
    /// `NormalizeVector` answers zero, and the `DiffAngMyToDef` cone test fails for every row under
    /// 90 degrees.
    fn neuter(state: &Possessing, first_frame: bool) {
        state.player.set_invincible(true);
        state.player.set_alpha(ALPHA_INVISIBLE);
        // `stop_playing` is a one-shot the engine consumes.
        state.player.set_muted(true, first_frame);
        if let Some(offset) = state.debug_flags_offset {
            state.player.set_no_attack(offset, true);
        }
        // Nothing recomputes `scaleSize` (its writers are the `ChrCtrl` constructor and
        // `SetScaleSize`, called only at construction); re-asserted in case a respawn rebuilds the
        // body.
        if let Some(scale) = state.body_scale {
            state.player.set_body_scale(scale.worn);
        }
        Self::pin_and_report(state, "carried", state.last_position);
    }

    /// Pin the body's fall bookkeeping to a point, and log the target, the body's position, the
    /// `lastGroundedPosition` before and after, and `lastGroundedPosition.y - position.y` (the
    /// subtraction `CS::CSChrFallModule::GetFallDeathTime` makes and `CSChrFallModule::Update`
    /// charges on landing).
    ///
    /// The routine line is throttled to one a second ([`fall::colocation_line_due`]); the alarm (the
    /// body further below the target than its own `maxStepHeight`) is not.
    fn pin_and_report(state: &Possessing, phase: &str, target: [f32; 3]) {
        let before = state.player.fall_state();
        let pinned = state.player.pin_last_grounded(target);
        let alarm_m = fall::drift_alarm_m(before.max_step_height);
        let drift = fall::drift_below_m(target[1], before.body_y(), alarm_m);

        if let Some(below) = drift {
            possess_log(format_args!(
                "colocation: THE BODY IS {below:.2} m BELOW WHERE IT WAS PUT ({phase}) -- target \
                 {target}, body {body}. Its own step height is {alarm_m:.2} m, so this is not a \
                 step down: the co-location teleport was resolved somewhere else by the body's own \
                 character proxy, which `ChrCtrl::updatePos` integrates through \
                 `CSChrPhysicsModule::doUpdates` immediately AFTER draining our write, and which \
                 still carries a full-height capsule (half-height {half} m) whatever the render \
                 scale on `ChrCtrl+0x2d8` says. `lastGroundedPosition` is pinned to the BODY's \
                 height rather than the target's, so `CSChrFallModule` cannot charge this as a \
                 fall -- see crates/er-npc-possess/src/possess/fall.rs for the byte proof of that \
                 gate",
                target = describe_point(Some(target)),
                body = describe_point(before.position),
                half = describe_metres(before.capsule_half_height),
            ));
        } else if !fall::colocation_line_due() {
            return;
        }

        let after = state.player.fall_state();
        possess_log(format_args!(
            "colocation: {phase} -- wrote lastGroundedPosition <- {after_grounded} (target \
             {target}, was {before_grounded}, write={pinned}) | body at {body} | fall charge \
             lastGrounded.y - position.y = {charge} m before, {charge_after} m after. That \
             subtraction IS `CS::CSChrFallModule::GetFallDeathTime` (2.7.2.0 0x14044e320, the \
             SUBSS at 0x14044e382); `CSChrFallModule::Update` evaluates it only on a frame where \
             standingOnSolidGround is set, and charges hpMax * ratio(it) through \
             `CSChrDataModule::ChangeHP` with deathType=Fall. Positive means the engine believes \
             the body fell that far, and the pin holds it at or below zero at every subject size, \
             so this should read <= 0.00 whatever the creature is | onGround={ground} \
             touching={touching} falling={falling} | maxStep={step} m capsuleHalf={half} m \
             (UNSCALED -- the lock-on anchor's body scale writes `ChrCtrl+0x2d4..0x2dc` and the \
             `CSChrDataModule+0x54` mirror and touches no physics field, so a body worn at 0.47x \
             still collides at full height)",
            target = describe_point(Some(target)),
            before_grounded = describe_point(before.last_grounded),
            after_grounded = describe_point(after.last_grounded),
            body = describe_point(after.position),
            charge = describe_metres(before.charge_m()),
            charge_after = describe_metres(after.charge_m()),
            ground = describe_flag(after.on_ground),
            touching = describe_flag(after.touching_ground),
            falling = describe_flag(after.falling),
            step = describe_metres(after.max_step_height),
            half = describe_metres(after.capsule_half_height),
        ));
    }

    /// Undo [`Self::neuter`]. Returns whether every part of it took.
    fn restore(state: &Possessing) -> bool {
        let invincible = state.player.set_invincible(false);
        let alpha = state.player.set_alpha(ALPHA_OPAQUE);
        let muted = state.player.set_muted(false, false);
        let flags = state
            .debug_flags_offset
            .is_none_or(|offset| state.player.set_no_attack(offset, false));
        let scale = state
            .body_scale
            .is_none_or(|scale| state.player.set_body_scale(scale.original));
        invincible && alpha && muted && flags && scale
    }

    /// Cancel a spawn that never became drivable. None of [`Self::release_with`]'s steps apply;
    /// only the creature is owed.
    fn cancel_pending(pending: Pending, reason: Reason, despawn: bool) -> bool {
        let removed = if despawn && pending.despawn_on_release {
            spawn_game::despawn(pending.spawned.creature)
        } else {
            false
        };
        possess_log(format_args!(
            "spawn: cancelled c{:04} in roster slot {} after {} ms (reason={}) -- creature {}",
            pending.chr_id,
            pending.spawned.slot,
            pending.started.elapsed().as_millis(),
            reason.name(),
            if removed {
                "removed"
            } else if !despawn {
                "LEFT IN THE WORLD; RemoveChrIns is a game call and this is not the game thread"
            } else if pending.despawn_on_release {
                "COULD NOT BE REMOVED and is still in the world"
            } else {
                "left standing, as [spawn].despawn_on_release asks"
            }
        ));
        removed
    }

    /// Run the release, in order, whatever fails. See [`teardown`].
    fn release_with(&mut self, reason: Reason) -> PossessionOutcome {
        if let Some(pending) = self.pending.take() {
            // Only shutdown cancels a spawn in flight: nothing on screen shows one, so a double
            // tap would otherwise create and delete a creature (measured 2026-09-02: `spawn:
            // cancelled c2110 in roster slot 6 after 166 ms (reason=hotkey)`). The
            // `[spawn].readiness_ms` deadline ends one that never arrives.
            if reason != Reason::Shutdown {
                possess_log(format_args!(
                    "possess-hotkey: IGNORED -- a spawn has been coming up for {} ms. A press \
                     while one is in flight is not a cancel; wait for it, or let \
                     [spawn].readiness_ms end it",
                    pending.started.elapsed().as_millis(),
                ));
                self.pending = Some(pending);
                return PossessionOutcome::Accepted;
            }
            Self::cancel_pending(pending, reason, false);
            return PossessionOutcome::Accepted;
        }
        let Some(mut state) = self.active.take() else {
            // Shutdown and refusals call this unconditionally.
            return PossessionOutcome::Accepted;
        };
        // Every way a possession ends passes here. Not a `Step`: it reads nothing through the
        // creature.
        banner::clear();
        possess_log(format_args!("{}", state.net.summary()));
        let mut run = Teardown::new(reason);
        let (swizzled_com, original_vptr, patched_vptr) = (
            state.thunk.real_com(),
            state.thunk.original_vptr(),
            state.thunk.vtable_address(),
        );
        let release_point = state.release_point();
        run.run(|step| match step {
            // One atomic store; a step so it is ordered before everything that reads the creature.
            Step::StopHudRetarget => {
                hud::stop();
                true
            }
            Step::RestoreBody => Self::restore(&state),
            // The per-frame driver stopped at the `take()` above.
            Step::StopColocating => true,
            // Pinned before the move: `release_point` may be the airborne creature's
            // `lastGroundedPosition`, below where the body rode, which would read as a fall.
            Step::MovePlayer => {
                Self::pin_and_report(&state, "released", release_point);
                state.player.request_move(release_point, None)
            }
            Step::RestoreCameraSize => state.camera.restore(),
            Step::ClearCameraOverride => game::set_camera_override(None),
            // The team and the AI move request (`stop_move_intent` writes what
            // `CS::AiIns::ClearMoveRequest` writes) are handed back with the vtable, but only the
            // vtable restore decides this step: a mis-aggroed NPC is not a crash, a freed vtable is.
            Step::RestoreManipulatorVtable => {
                if let Some(team) = state
                    .original_team
                    .filter(|team| !state.creature.set_team_type(*team))
                {
                    possess_log(format_args!(
                        "lock-on: the creature's teamType could NOT be put back to {team} -- it \
                         stays on {}, which leaves it fighting its own side until the next map \
                         load",
                        chr_ins::TEAM_TYPE_CHARMED
                    ));
                }
                state.creature.stop_move_intent();
                game::Chr::restore_manipulator_vtable(swizzled_com, original_vptr, patched_vptr)
            }
            // After the override clear, always; see `Step::DespawnCreature`.
            Step::DespawnCreature => match state.spawned {
                // The map placed this character.
                None => true,
                Some(body) if !body.despawn_on_release => true,
                // `CreatureGone` means `ChrCtrl.owner` no longer points back: the game destroyed
                // it. `RemoveChrIns` hands its argument to `CSDelayDeleteMan`, so a second call
                // would queue a freed `ChrIns` again, and `spawn_game::despawn`'s mapped-qword
                // guard cannot tell freed heap apart. (`Poll::Vanished` refuses the same on the
                // pending path.)
                Some(body) if reason == Reason::CreatureGone => {
                    possess_log(format_args!(
                        "spawn: the creature in roster slot {} was removed by the GAME, so \
                         RemoveChrIns is NOT being called on it -- a second removal would queue an \
                         already-freed ChrIns for a second destruction",
                        body.spawned.slot
                    ));
                    true
                }
                // `DLL_PROCESS_DETACH` runs off the game thread under the loader lock, and
                // `RemoveChrIns` walks four singletons and `DLPanic`s if one is missing, so on
                // shutdown the creature (an ordinary `EnemyIns` with its AI back) is left for the
                // next map load.
                Some(body) => {
                    if reason == Reason::Shutdown {
                        possess_log(format_args!(
                            "spawn: the creature in roster slot {} is being LEFT IN THE WORLD -- \
                             RemoveChrIns is a game call and DLL_PROCESS_DETACH is not the game \
                             thread. It has its own AI back and the next map load clears it",
                            body.spawned.slot
                        ));
                        true
                    } else {
                        spawn_game::despawn(body.spawned.creature)
                    }
                }
            },
            Step::LiftSaveSuppression => true,
        });
        possess_log(format_args!("{}", run.line()));
        if run.has_critical_failure() {
            // Leak the page: the game may still dispatch through it.
            core::mem::forget(state.thunk);
            return PossessionOutcome::Refused(
                "the manipulator override could not be cleared".to_owned(),
            );
        }
        drop(state);
        PossessionOutcome::Accepted
    }

    /// Look the creature up in the shipped table and apply the player's `[chr.cNNNN]` corrections.
    ///
    /// `unusable` is applied before `usable`, so an animation listed in both is offered.
    fn build_moveset(chr_id: u32, request: &PossessionRequest) -> Option<Dispatcher> {
        let mut moveset = moveset_table::lookup(chr_id)?;
        let overrides = crate::config::chr_override(chr_id);
        if let Some(over) = overrides.as_ref() {
            for animation in &over.unusable {
                moveset.deny(*animation, Denial::UnusableAtRuntime);
            }
            for animation in &over.usable {
                moveset.admit(*animation);
            }
        }
        if moveset.is_empty() {
            // Everything was denied, by the table or the player.
            return None;
        }
        let mut dispatcher = Dispatcher::new(moveset, request.mapping, request.buttons);
        for (name, animation) in overrides.iter().flat_map(|over| over.pin.iter()) {
            // Case-insensitive, so `R2 = 3046` works.
            match Input::ALL
                .iter()
                .find(|input| name.eq_ignore_ascii_case(input.name()))
            {
                Some(input) => dispatcher.pin(*input, *animation),
                None => possess_log(format_args!(
                    "moveset: [chr.c{chr_id:04}] pin names input \"{name}\", which is not one of \
                     r1/r2/l1/l2 -- ignored"
                )),
            }
        }
        Some(dispatcher)
    }

    /// One frame of the moveset: watch what is playing, then act on what was pressed.
    ///
    /// The watchdog runs before any press, so a forced idle is not overwritten by a request fired
    /// the same frame.
    ///
    /// `moving` is the gait actually written into `AiIns.walkType`, not whether a stick was
    /// touched; they differ when the request was refused and the body stands still.
    fn tick_moveset(state: &mut Possessing, moving: bool) {
        let Some(dispatcher) = state.moveset.as_mut() else {
            return;
        };
        // Page turns fire nothing, so they are handled before every early return below, mid-swing
        // included. One pad read gives both the face and page levels.
        let (face_held, page_held) = crate::input::read_moveset_inputs(dispatcher.buttons());
        let page_pressed = state.pages.feed(page_held);
        for hand in Hand::ALL {
            if page_pressed & (1 << hand.index()) == 0 {
                continue;
            }
            match dispatcher.turn_page(hand) {
                PageTurn::Turned { page, pages } => {
                    let leads = |input: Input| match dispatcher.leads_with(input) {
                        Some(entry) => format!("{} {}", input.name(), entry.fire),
                        None => format!("{} nothing", input.name()),
                    };
                    let [first, second] = hand.inputs();
                    possess_log(format_args!(
                        "moveset: {} attack set {page}/{pages} -- {}, {}",
                        hand.name(),
                        leads(first),
                        leads(second),
                    ));
                    // The banner highlights the hand that moved; the derived file is rewritten too.
                    Self::publish_banner(state.chr_id, dispatcher, Some(hand));
                    Self::write_derived(
                        state.chr_id,
                        &state.camera,
                        state.creature,
                        Some(dispatcher),
                    );
                }
                PageTurn::OnePage => {
                    if !state.reported_one_page[hand.index()] {
                        state.reported_one_page[hand.index()] = true;
                        possess_log(format_args!(
                            "moveset: c{:04} has only one {} attack set, so that page key does \
                             nothing here",
                            state.chr_id,
                            hand.name(),
                        ));
                    }
                }
            }
        }

        let pressed = state.face.feed(face_held);
        // The engine's dispatch bit, not "we wrote the field": a press that fired nothing must not
        // hold the watchdog off. See [`Sample::input_consumed`].
        let consumed = state.creature.animation_request_dispatched();
        // Read once and shared by the buffered and fresh press, so they agree on what plays.
        let frame = state.creature.current_anim_frame();
        let playing = frame.map(|frame| Playing {
            animation: frame.animation,
            elapsed_s: frame.local_time,
            length_s: frame.anim_length,
            // Filled in by `Dispatcher::reading`, which owns the table this is asked against.
            is_known_move: false,
            cancel_allowed: state.creature.attack_cancel_allowed(),
        });
        let reading = dispatcher.reading(playing);
        Self::report_availability(&mut state.reported_availability, frame, playing, reading);
        let mut availability = reading.availability;

        {
            // Every frame, including those with nothing playing, so `ReturnedToNeutral` fires
            // when a creature stops animating.
            let sample = Sample {
                animation: frame.map_or(IDLE_ANIMATION, |frame| frame.animation),
                local_time: frame.and_then(|frame| frame.local_time),
                // Must match the chain gate's answer.
                is_known_move: reading.source != Source::NotOurMove,
                input_consumed: consumed,
                now_ms: state.elapsed_ms,
            };
            match state.watchdog.observe(sample) {
                Verdict::Fine => {}
                Verdict::ReturnedToNeutral => dispatcher.on_neutral(),
                Verdict::ForceIdle { idle, blame } => {
                    state.creature.request_animation(idle);
                    dispatcher
                        .moveset_mut()
                        .deny(blame, Denial::UnusableAtRuntime);
                    // A press queued behind a softlock is stale, and `on_neutral` does not reset
                    // while one waits.
                    dispatcher.forget_buffered_press();
                    dispatcher.on_neutral();
                    // `elapsed_ms` is the possession clock; the stuck time is
                    // `[mapping].watchdog_seconds` by construction.
                    possess_log(format_args!(
                        "moveset: animation {blame} stopped ADVANCING -- its playhead did not \
                         move for the full [mapping].watchdog_seconds while nothing was asked of \
                         it -- and was forced back to idle {} ms into this possession, denied for \
                         the rest of this session. It is in {} as unusable-at-runtime; copy it \
                         into er-npc-possess.toml under [chr.c{:04}] to keep it denied.",
                        state.elapsed_ms,
                        crate::config::DERIVED_CONFIG_FILE_NAME,
                        state.chr_id,
                    ));
                    Self::write_derived(
                        state.chr_id,
                        &state.camera,
                        state.creature,
                        Some(dispatcher),
                    );
                    return;
                }
            }
        }

        // Skips the distance sweep a `Context` needs.
        if pressed == 0 && !dispatcher.is_holding() {
            return;
        }
        // `requestAnimationId` holds one id per frame; a second write would discard the first.
        if state.creature.animation_request_pending() {
            return;
        }
        let context = Context {
            distance_m: game::nearest_hostile_distance(state.creature),
            locomotion: if moving {
                Locomotion::Moving
            } else {
                Locomotion::Neutral
            },
            now_ms: state.elapsed_ms,
        };

        // The older, buffered press goes first.
        match dispatcher.release(context, availability) {
            Released::Nothing => {}
            Released::Fire(_, chosen) => {
                Self::fire_chosen(
                    state.creature,
                    &mut state.watchdog,
                    &mut state.reported_movement_fire,
                    chosen,
                );
                // The slot is spent, so a press this frame buffers instead of being dropped.
                availability = Availability::Committed;
            }
            Released::Expired(input) => possess_log(format_args!(
                "moveset: the {} press made while the creature was mid-attack waited out \
                 [mapping] input_buffer_ms and was dropped. Raise it if you want presses made \
                 early in a long animation to still arrive.",
                input.name(),
            )),
            Released::Empty(input, reason) => {
                Self::report_dead_input(&mut state.reported_dead_input, state.chr_id, input, reason)
            }
        }

        if pressed == 0 {
            return;
        }
        let Some(input) = Input::ALL
            .iter()
            .copied()
            .find(|input| pressed & (1 << Self::input_bit(*input)) != 0)
        else {
            return;
        };
        match dispatcher.press(input, context, availability) {
            Press::Fire(chosen) => Self::fire_chosen(
                state.creature,
                &mut state.watchdog,
                &mut state.reported_movement_fire,
                chosen,
            ),
            Press::Waiting(held) => {
                if !state.reported_buffered_press {
                    state.reported_buffered_press = true;
                    possess_log(format_args!(
                        "moveset: {} landed while the creature was still committed to what it is \
                         playing, so it is waiting rather than cancelling it. It fires the moment \
                         the game says a chain is allowed, or when the animation ends -- \
                         whichever comes first. {}",
                        input.name(),
                        match held {
                            Held::Queued => "Nothing else was waiting.",
                            Held::Replaced => "It replaced an earlier press; only one is kept.",
                        },
                    ));
                }
            }
            Press::Nothing(reason) => {
                Self::report_dead_input(&mut state.reported_dead_input, state.chr_id, input, reason)
            }
        }
    }

    /// Log what the availability oracle read and which branch it took, once per change of the
    /// resolved state. Takes one field because the caller holds a borrow of `moveset`.
    fn report_availability(
        reported: &mut Option<(Availability, Source)>,
        frame: Option<AnimFrame>,
        playing: Option<Playing>,
        reading: Reading,
    ) {
        let now = (reading.availability, reading.source);
        if *reported == Some(now) {
            return;
        }
        *reported = Some(now);
        let clock = |value: Option<f32>| match value {
            Some(value) => format!("{value:.3}"),
            None => "unread".to_owned(),
        };
        possess_log(format_args!(
            "moveset: availability={} via {} -- anim={} playhead={}/{} taeCancels={}",
            match reading.availability {
                Availability::Idle => "idle",
                Availability::Chainable => "chainable",
                Availability::Committed => "committed",
            },
            reading.source.name(),
            frame.map_or("none".to_owned(), |frame| frame.animation.to_string()),
            clock(frame.and_then(|frame| frame.local_time)),
            clock(frame.and_then(|frame| frame.anim_length)),
            match playing.and_then(|playing| playing.cancel_allowed) {
                Some(true) => "cancel-allowed",
                Some(false) => "cancel-denied",
                None => "unread",
            },
        ));
    }

    /// Fire a chosen move and arm the watchdog. Takes fields because callers borrow `moveset`.
    fn fire_chosen(
        creature: Chr,
        watchdog: &mut Watchdog,
        reported_movement_fire: &mut bool,
        chosen: table::Move,
    ) {
        if !Self::fire(creature, chosen) {
            return;
        }
        watchdog.armed_with(chosen.fire);
        // A dodge that plays in place is a locomotion fault, not a dead button; logged once.
        if chosen.bucket == Bucket::Movement && !*reported_movement_fire {
            *reported_movement_fire = true;
            possess_log(format_args!(
                "moveset: fired movement animation {} -- if the creature animated but did not \
                 travel, that is the locomotion layer and not this button being dead; the press \
                 was honoured and the clip is running",
                chosen.fire,
            ));
        }
    }

    /// Logged once per possession per input.
    fn report_dead_input(reported: &mut [bool; 4], chr_id: u32, input: Input, reason: NoMove) {
        if reported[Self::input_bit(input)] {
            return;
        }
        reported[Self::input_bit(input)] = true;
        possess_log(format_args!(
            "moveset: {} has nothing to fire on c{:04} ({}). See {} for what this creature has \
             and why the rest was withheld.",
            input.name(),
            chr_id,
            reason.explanation(),
            crate::config::DERIVED_CONFIG_FILE_NAME,
        ));
    }

    /// Fire one move, by whichever of the two paths its prefix says.
    ///
    /// `Prefix::Event` (4,667 of the shipped moves) is the field write at `CSChrEventModule+0x18`,
    /// which needs no game address; the rest go through `PlayAnimationByBehaviorName`.
    fn fire(creature: Chr, chosen: table::Move) -> bool {
        if chosen.prefix.is_field_write() {
            return creature.request_animation(chosen.fire);
        }
        // `%04d`: the graph's literals are `W_Step6000` and `W_Event0000`; an unpadded id no-ops.
        let mut name: Vec<u16> = chosen.prefix.name().encode_utf16().collect();
        name.extend(format!("{:04}", chosen.fire).encode_utf16());
        name.push(0);
        creature.play_animation_by_name(&name)
    }

    const fn input_bit(input: Input) -> usize {
        match input {
            Input::R1 => 0,
            Input::R2 => 1,
            Input::L1 => 2,
            Input::L2 => 3,
        }
    }

    /// Put what the four buttons do onto the screen, for the render thread to pick up; the
    /// on-screen counterpart of [`Self::write_derived`]. `flash` names the hand whose page key
    /// caused this publish. Called on possession start and page turns only (the name lookup walks
    /// the 408-row catalogue).
    fn publish_banner(chr_id: u32, dispatcher: &Dispatcher, flash: Option<Hand>) {
        banner::publish(banner::Banner::from_dispatcher(
            chr_id,
            crate::picker::catalog::name_of(chr_id),
            dispatcher,
            flash,
        ));
    }

    /// Write `er-npc-possess.derived.toml`, best-effort and silently (the game directory can be
    /// read-only). The camera and HUD blocks are appended after the moveset's.
    fn write_derived(
        chr_id: u32,
        camera: &camera::Session,
        creature: Chr,
        dispatcher: Option<&Dispatcher>,
    ) {
        let mut text = match dispatcher {
            Some(dispatcher) => {
                let mut text = derived::render(chr_id, dispatcher.moveset(), &dispatcher.summary());
                text.push_str(&derived::pages_block(dispatcher));
                text
            }
            // Still written, so the previous possession's file does not linger.
            None => derived::render(
                chr_id,
                &moveset_table::Moveset::default(),
                "no shipped moveset",
            ),
        };
        text.push_str(&camera.derived_block(chr_id));
        text.push_str(&Self::hud_block(chr_id, creature));
        let _ = std::fs::write(crate::config::DERIVED_CONFIG_FILE_NAME, text);
    }

    /// The `[hud]` block: which character the bars are reading, and why, for this creature.
    fn hud_block(chr_id: u32, creature: Chr) -> String {
        let decision = match hud::outcome().off_reason() {
            Some(off) => hud::Decision::Off(off),
            None if !crate::config::hud().enabled => hud::Decision::Off(hud::Off::Disabled),
            None => match hud::read_source(creature.address()) {
                Some(source) => hud::Decision::Driving(source),
                None => hud::Decision::Off(hud::Off::Unreadable),
            },
        };
        hud::render_derived(chr_id, &decision)
    }

    /// One frame of an active possession. Called from the FrameBegin task.
    fn tick_active(&mut self) {
        let Some(state) = self.active.as_mut() else {
            return;
        };
        // Everything below reads through the creature, which can despawn between frames.
        if !state.creature.is_live() {
            possess_log(format_args!(
                "possession: the possessed character stopped resolving after {} frames",
                state.frames
            ));
            self.release_with(Reason::CreatureGone);
            return;
        }
        if state.release_on_death && state.creature.is_dead() {
            possess_log(format_args!(
                "possession: the possessed character died after {} frames",
                state.frames
            ));
            self.release_with(Reason::CreatureDied);
            return;
        }

        state.frames = state.frames.saturating_add(1);
        let first_frame = state.frames == 1;
        // A real clock: the combo window is in milliseconds and the frame rate varies.
        state.elapsed_ms = u64::try_from(state.started.elapsed().as_millis()).unwrap_or(u64::MAX);

        // Cached while the creature is alive, for the release point.
        if let Some(position) = state.creature.position() {
            state.last_position = position;
        }
        if let Some(grounded) = state.creature.last_grounded_position() {
            state.last_grounded = Some(grounded);
        }
        if let Some(on_ground) = state.creature.standing_on_solid_ground() {
            state.last_on_ground = on_ground;
        }

        Self::neuter(state, first_frame);

        // Re-asserted: something else can null the camera override.
        if !game::camera_override_is(state.creature) {
            game::set_camera_override(Some(state.creature));
        }
        // An aggro transition, a `TemporaryTeamType` slot or a respawn can put the team back.
        if state.original_team.is_some()
            && state.creature.team_type() != Some(chr_ins::TEAM_TYPE_CHARMED)
        {
            state.creature.set_team_type(chr_ins::TEAM_TYPE_CHARMED);
        }
        // Nothing in the game writes `ChrExFollowCam+0x468`, but its constructor sets -1, so a
        // camera rebuilt by a warp or map load would lose the size. `refresh` first: a live
        // `[camera]` edit reinstalls the whole patch.
        if state.camera.refresh() {
            possess_log(format_args!("{}", state.camera.log_line()));
            Self::write_derived(
                state.chr_id,
                &state.camera,
                state.creature,
                state.moveset.as_ref(),
            );
        }
        state.camera.reassert();

        // Every frame, so a live `[hud] enabled` edit applies mid-possession.
        if crate::config::hud().enabled {
            hud::follow(state.creature.address());
        } else {
            hud::stop();
        }

        // Co-locate: the player's real body follows the creature (net position, compass, release
        // point).
        state
            .player
            .request_move(state.last_position, state.creature.yaw());

        let movement = crate::config::movement();
        let stick = game::read_move_stick(&movement);
        let write = intent::intent(
            state.last_position,
            state.creature.yaw().unwrap_or(0.0),
            stick,
            movement.speed_scale,
            movement.turn_deadzone_deg,
        );
        // The aim becomes a facing: attacks take their orientation from 1.16.2 `FUN_1403fb0b0`,
        // which bends toward the camera only when the `IsPlayerIns` vtable predicate is true, so
        // an `EnemyIns` fires along its body. `wantToMoveTo` with `turnTarget = TARGET_SELF`
        // becomes `aiIns+0xc3f0`, which `[vt+0x50]` differences against the live orientation
        // outside the `walkType` gate, so the body turns even standing still.
        let aim = intent::aim(
            state.last_position,
            camera::game::look_yaw(),
            state.creature.lock_on_target_pos(),
        );
        let write = match aim {
            Some(aim) => write.aiming_at(aim.point),
            None => write,
        };
        Self::tick_moveset(state, write.moving());

        // After the moveset tick and outside every input gate.
        if state.net.due(state.frames) {
            let creature_category = if state.creature.is_live() {
                // Both NPC categories route identically against a remote player, so 1.16.2
                // `FUN_1403f3e30` need not be resolved; see `netdamage::Category::is_npc`.
                netdamage::Category::LocalNpc
            } else {
                netdamage::Category::None
            };
            for line in state.net.observe(
                creature_category,
                &game::players_in_world(),
                game::last_received_damage_packet(),
                state.frames,
            ) {
                possess_log(format_args!("{line}"));
            }
        }
        // The AI move request below is the whole mechanism: the engine derives direction, gait,
        // facing (`AiIns::UpdateMovement` -> 1.16.2 `FUN_1402c9410`) and clip from it. A vector
        // staged by this crate would slide the body under any clip and never turn it.
        if first_frame {
            let (walk, target_x) = state
                .creature
                .read_move_intent()
                .unwrap_or((i32::MIN, f32::NAN));
            possess_log(format_args!(
                "movement: gait={} | AI read-back after our \
                 own write: walkType={walk} wantToMoveTo.x={target_x:.2} (ours was {:.2}). A \
                 disagreement here means the goal machine still zeroes walkType from one of its \
                 six lifecycle sites. It now MATTERS: with the manual stage removed, this request \
                 is the whole mechanism -- the engine derives the direction, the gait, the facing \
                 and the clip from it, the same way it does for every unpossessed creature",
                write.walk_type, write.target[0],
            ));
        }
        // Movement telemetry: input read, gait and target, and the field read-back. One line per
        // 60 frames while an input is held, by frame count (`scripts/check-no-timeouts.py` bans
        // `elapsed()` gates).
        const MOVEMENT_LOG_EVERY_FRAMES: u64 = 60;
        let telemetry_due = state
            .last_movement_log
            .is_none_or(|at| state.frames.saturating_sub(at) >= MOVEMENT_LOG_EVERY_FRAMES);
        if stick.is_some() && telemetry_due {
            state.last_movement_log = Some(state.frames);
            possess_log(format_args!(
                "movement: input READ -- c{:04} gait={} target=({:.2}, {:.2}, {:.2}) \
                 turnTarget={} | \
                 creature at ({:.2}, {:.2}, {:.2}) yaw={:.3} | field read-back: walk_type={:?} \
                 want_to_move_to={:?} | staged={:?} published={:?} proxyFlags={:?} \
                 rootMotion2={:?} posNow={:?} anim={:?} gaitScale={:.2}. THE READ, and this \
                 crate now WRITES none of staged/published -- both are the engine's own work, \
                 derived from the walkType/wantToMoveTo request above. staged non-zero means \
                 [vt+0x50] computed a move vector of its own, which is the whole mechanism now \
                 that the manual stage is gone; staged ZERO with walk_type 2 means the request \
                 reached the field and the engine still declined it. Their FOURTH component is \
                 dot(direction, modelMatrix.row4) -- row4 is the TRANSLATION row, so w tracks the \
                 creature's position and is SUPPOSED to; [vt+0x50] computes the same value, and \
                 it was invisible until now only because this line printed three. rootMotion2 is \
                 the body's own displacement: NON-ZERO with posNow constant is a clip playing \
                 against something that holds the body. proxyFlags is a control, not a suspect: \
                 it reads 0",
                state.chr_id,
                write.walk_type,
                write.target[0],
                write.target[1],
                write.target[2],
                write.turn_target,
                state.last_position[0],
                state.last_position[1],
                state.last_position[2],
                state.creature.yaw().unwrap_or(f32::NAN),
                state.creature.read_walk_type(),
                state.creature.read_want_to_move_to(),
                state.creature.staged_move_vector(),
                state.creature.published_move_vector(),
                state.creature.chr_proxy_flags(),
                state.creature.root_motion_squared(),
                // Re-read, so it is the same instant as `rootMotion`.
                state.creature.position(),
                state
                    .creature
                    .current_anim_frame()
                    .map(|frame| (frame.animation, frame.local_time)),
                write.gait_scale(),
            ));
        }
        // Aim telemetry, every 60 frames, not gated on an input (aiming is done standing still).
        const AIM_LOG_EVERY_FRAMES: u64 = 60;
        let aim_due = state
            .last_aim_log
            .is_none_or(|at| state.frames.saturating_sub(at) >= AIM_LOG_EVERY_FRAMES);
        if aim_due {
            state.last_aim_log = Some(state.frames);
            possess_log(format_args!(
                "aim: source={} yaw={} point={:?} | body yaw={:.3} | ChrExFollowCam+0x154 \
                 camera yaw={:?} | \
                 ChrIns+0xd0 lockOnTargetPos={:?} | wantToMoveTo written={:?} teamType={:?} \
                 (worn={}). THE READ. source=camera with a non-None lockOnTargetPos means the \
                 lock point was REFUSED -- it is out of the 0.1..50 band or more than 60 degrees \
                 off the camera, which is the freshness test standing in for a lock-on state bit \
                 the override makes unreadable. source=none means the camera did not read at all \
                 and the body is being left facing wherever it walks, i.e. the OLD behaviour. \
                 `body yaw` converging on `yaw` over a few frames is the feature working; the \
                 convergence RATE is the creature's own NpcParam turn rate and is not ours",
                aim.map_or("none", |aim| aim.source.name()),
                aim.map_or_else(|| "n/a".to_owned(), |aim| format!("{:.3}", aim.yaw)),
                aim.map(|aim| aim.point),
                state.creature.yaw().unwrap_or(f32::NAN),
                camera::game::look_yaw(),
                state.creature.lock_on_target_pos(),
                write.aim,
                state.creature.team_type(),
                chr_ins::TEAM_TYPE_CHARMED,
            ));
        }
        // Read back right after our store: agreeing here but 0 next frame puts the clearer between
        // this task and `[vt+0x50]`; disagreeing here means the store never landed.
        let stored = state.creature.write_move_intent(write);
        if telemetry_due {
            let after = state.creature.read_move_intent();
            let agrees = after.is_some_and(|(walk, _)| walk == write.walk_type);
            if !stored || !agrees {
                possess_log(format_args!(
                    "movement: c{:04} THE WRITE DID NOT HOLD -- stored={stored}                      immediate-read-back={after:?} (we wrote walkType={}). This line is throttled,                      not once-per-possession: the previous version logged only on the first frame,                      so a request that started failing mid-possession was invisible and the                      creature simply stopped taking orders with nothing in the log. stored=false                      means our own store was refused -- the AiIns identity round trip failed.                      stored=true with a disagreeing read-back means something cleared it within                      the same frame",
                    state.chr_id, write.walk_type,
                ));
            }
        }
        if !stored && first_frame {
            possess_log(format_args!(
                "movement: the AiIns identity round trip did not close, so no movement intent is \
                 being written -- the character is possessed and camera-followed but will not \
                 walk. The check is exact (AiIns.comThinkOwner must BE the manipulator's inline \
                 member, which must point back at this ChrCtrl), so a failure means either a \
                 build whose ComManipulator/AiIns layout moved or an AiIns that is no longer \
                 live. Movement itself does not depend on this: it is staged at \
                 ComManipulator+0x140, one step downstream of the AI"
            ));
        }
    }
}

impl NpcPossessionEngine {
    /// Ask the game to create the creature `[spawn]` names, and start waiting for it.
    ///
    /// Returns `Accepted` once the `ChrIns` exists, not when it is drivable; the state machine
    /// treats that as an active possession.
    fn begin_spawn(&mut self, request: &PossessionRequest, player: Chr) -> PossessionOutcome {
        let settings = request.target.spawn;
        let Some(position) = player.position() else {
            return PossessionOutcome::Refused("the player's position did not read".to_owned());
        };
        let yaw = player.yaw().unwrap_or(0.0);
        // In front of the player, at the player's height; see `intent::ahead_of`.
        let place_at = intent::ahead_of(position, yaw, settings.distance_m);
        let spec = SpawnSpec {
            chr_id: settings.chr_id,
            npc_param_id: settings.resolved_npc_param_id(),
            npc_think_id: settings.npc_think_id,
            position: place_at,
            yaw,
        };
        let spawned = match spawn_game::spawn(&spec) {
            Ok(spawned) => spawned,
            Err(reason) => {
                Self::write_spawn_refusal(settings.chr_id, &reason);
                return PossessionOutcome::Refused(reason);
            }
        };
        possess_log(format_args!(
            "spawn: created c{:04} (NpcParam {}) as ChrIns=0x{:x} in buddy roster slot {} -- \
             waiting up to {} ms for it to become drivable. Nothing is pumped while it loads: \
             EneDatManImp::Update walks every slot each frame from the game's own STEP_Update",
            settings.chr_id,
            spec.npc_param_id,
            spawned.creature.address(),
            spawned.slot,
            settings.readiness_ms,
        ));
        self.pending = Some(Pending {
            spawned,
            player,
            request: *request,
            readiness: Readiness::new(u64::from(settings.readiness_ms)),
            caps: layout::ene_dat_cap_offsets(game_file_version()),
            place_at,
            place_from: position,
            configured_distance_m: settings.distance_m,
            place_yaw: yaw,
            started: std::time::Instant::now(),
            reported: None,
            despawn_on_release: settings.despawn_on_release,
            chr_id: settings.chr_id,
        });
        PossessionOutcome::Accepted
    }

    /// One frame of waiting for a spawned creature to come up.
    fn tick_pending(&mut self) {
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let elapsed = u64::try_from(pending.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let caps = pending.caps;
        let spawned = pending.spawned;
        let verdict = pending
            .readiness
            .observe(elapsed, |gate| spawn_game::evaluate(&spawned, caps, gate));
        match verdict {
            Poll::Waiting(gate) => {
                if pending.reported != Some(gate) {
                    pending.reported = Some(gate);
                    possess_log(format_args!(
                        "spawn: c{:04} is waiting on {} ({} ms elapsed)",
                        pending.chr_id,
                        gate.name(),
                        elapsed
                    ));
                }
            }
            Poll::Ready => {
                let pending = self.pending.take().expect("checked above");
                self.finish_spawn(pending, elapsed);
            }
            // The game took it away -- `EnemyIns::InitializeCharacterRendering` self-despawns a
            // character whose caps loaded but yielded no FLVER. The pointer is already dead, so
            // this drops it and must not call `RemoveChrIns` again.
            Poll::Vanished => {
                let pending = self.pending.take().expect("checked above");
                let reason = format!(
                    "the game removed c{:04} itself after {elapsed} ms, which is what it does to a \
                     character whose assets loaded but produced no model",
                    pending.chr_id
                );
                possess_log(format_args!("spawn: {reason}"));
                Self::write_spawn_refusal(pending.chr_id, &reason);
            }
            Poll::Expired(gate) => {
                let reached = pending.readiness.reached();
                let pending = self.pending.take().expect("checked above");
                // Both the gate it died on and the furthest one reached.
                let reason = format!(
                    "c{:04} was still waiting on {} after {elapsed} ms (furthest stage reached: \
                     {}): {}",
                    pending.chr_id,
                    gate.name(),
                    reached.map_or("none", Gate::name),
                    gate.stuck_means()
                );
                possess_log(format_args!("spawn: giving up -- {reason}"));
                Self::write_spawn_refusal(pending.chr_id, &reason);
                Self::cancel_pending(pending, Reason::SpawnTimedOut, true);
            }
        }
    }

    /// The creature is drivable. Put it where the press asked for it and wear it.
    fn finish_spawn(&mut self, pending: Pending, elapsed: u64) {
        // Placed now, not at spawn: the creature path of `CreateCharacter` ignores the request's
        // position (see `layout::chr_spawn_request`), and `hit_radius` reads only after
        // `InitForEnemy`. See `crate::spawn::placement`.
        let placement = placement::place(
            pending.configured_distance_m,
            pending.spawned.creature.hit_radius(),
            pending.player.hit_radius(),
        );
        let place_at = if placement.creature_radius_m.is_some() {
            intent::ahead_of(pending.place_from, pending.place_yaw, placement.distance_m)
        } else {
            pending.place_at
        };
        let placed = pending
            .spawned
            .creature
            .request_move(place_at, Some(pending.place_yaw));
        possess_log(format_args!(
            "spawn: c{:04} became drivable after {elapsed} ms; {}",
            pending.chr_id,
            if placed {
                format!("placed in front of the player {}", placement.describe())
            } else {
                "COULD NOT BE PLACED, so it is wherever InitEnemyChrBaseData left it".to_owned()
            }
        ));
        let body = SpawnedBody {
            spawned: pending.spawned,
            despawn_on_release: pending.despawn_on_release,
        };
        let provenance = format!("mode=spawn slot={}", pending.spawned.slot);
        match self.enter(
            pending.spawned.creature,
            pending.player,
            &pending.request,
            &provenance,
            Some(body),
        ) {
            PossessionOutcome::Accepted => {}
            outcome => {
                // An untracked creature would never be removed.
                let reason = format!(
                    "c{:04} loaded but could not be possessed: {}",
                    pending.chr_id,
                    outcome.describe()
                );
                possess_log(format_args!("spawn: {reason}"));
                Self::write_spawn_refusal(pending.chr_id, &reason);
                if pending.despawn_on_release {
                    spawn_game::despawn(pending.spawned.creature);
                }
            }
        }
    }

    /// `er-npc-possess.derived.toml`, best-effort, for a press that produced no creature.
    fn write_spawn_refusal(chr_id: u32, reason: &str) {
        let _ = std::fs::write(
            crate::config::DERIVED_CONFIG_FILE_NAME,
            derived::render_spawn_refusal(chr_id, reason),
        );
    }

    /// Decide how big the player's body has to be for the lock-on reticle to land on the creature,
    /// apply it, and say what was decided.
    ///
    /// Always logs which of its outcomes happened. A failed write still answers `Some`, because the
    /// release restores from it and the write may have partly landed.
    fn plan_body_scale(creature: Chr, player: Chr) -> Option<BodyScale> {
        let (Some(creature_height), Some(player_height)) =
            (creature.hit_height(), player.hit_height())
        else {
            possess_log(format_args!(
                "lock-on anchor: NOT adapted -- CSChrPhysicsModule+0x340 hitHeight did not read on \
                 the creature, the player, or both. The reticle stays on the body's own model, \
                 which on a large creature draws it near the feet"
            ));
            return None;
        };
        let Some(scale) = body_size::scale_for(creature_height, player_height) else {
            possess_log(format_args!(
                "lock-on anchor: NOT adapted -- hitHeight read {creature_height:.2} m (creature) \
                 and {player_height:.2} m (player), and at least one of those is not a plausible \
                 body. The reticle stays on the body's own model"
            ));
            return None;
        };
        if !body_size::worth_applying(scale) {
            possess_log(format_args!(
                "lock-on anchor: nothing to do -- the creature is {creature_height:.2} m against \
                 the body's {player_height:.2} m, so the reticle is already where it belongs"
            ));
            return None;
        }
        let Some(original) = player.body_scale() else {
            possess_log(format_args!(
                "lock-on anchor: NOT adapted -- ChrCtrl+0x2d4 did not read on the player's body, \
                 so there is nothing to put back afterwards and nothing is written"
            ));
            return None;
        };
        let worn = body_size::worn_scale(original, scale);
        if player.set_body_scale(worn) {
            possess_log(format_args!(
                "lock-on anchor: the body is stretched {scale:.2}x VERTICALLY ({creature_height:.2} \
                 m creature / {player_height:.2} m body), which lifts its lock-on dummy to the \
                 creature's own height. ChrCtrl+0x2d8 {:.2} -> {:.2}; X and Z are untouched. This \
                 is the RENDER transform only -- the body's hurtbox and collision do not move -- \
                 and it is what the reticle is drawn on, because the body is what your lock-on \
                 finds while the creature is the subject",
                original[1], worn[1],
            ));
        } else {
            possess_log(format_args!(
                "lock-on anchor: the {scale:.2}x vertical stretch did NOT fully land on \
                 ChrCtrl+0x2d8. The reticle may still be low, and release will put {original:?} \
                 back regardless"
            ));
        }
        Some(BodyScale { original, worn })
    }

    /// Wear `creature`: install the thunk, move the camera, neuter the player's body and build the
    /// moveset.
    ///
    /// Shared by the found and spawned paths; `spawned` tells the teardown whether it owes a
    /// despawn.
    fn enter(
        &mut self,
        creature: Chr,
        player: Chr,
        request: &PossessionRequest,
        provenance: &str,
        spawned: Option<SpawnedBody>,
    ) -> PossessionOutcome {
        let Some(real_com) = creature.real_manipulator() else {
            return PossessionOutcome::Refused("the target has no manipulator".to_owned());
        };
        let Some(thunk) = Thunk::build(real_com) else {
            return PossessionOutcome::Refused("could not reserve the thunk page".to_owned());
        };
        if !creature.install_manipulator_vtable(
            thunk.real_com(),
            thunk.original_vptr(),
            thunk.vtable_address(),
        ) {
            return PossessionOutcome::Refused(
                "the creature's manipulator vtable was not the one we copied".to_owned(),
            );
        }
        if !game::set_camera_override(Some(creature)) {
            // Roll back the vtable, or the creature is left with nobody driving it.
            game::Chr::restore_manipulator_vtable(
                thunk.real_com(),
                thunk.original_vptr(),
                thunk.vtable_address(),
            );
            return PossessionOutcome::Refused("could not move the camera".to_owned());
        }

        let debug_flags_offset = layout::debug_flags_offset(game_file_version());
        if debug_flags_offset.is_none() {
            possess_log(format_args!(
                "neuter: ChrIns.debugFlags has no known offset for {} -- the no-attack flag is \
                 being SKIPPED rather than written to a guessed address (it is +0x538 on 2.7.2.0 \
                 and was +0x530 on 1.16.2, and the wrong one lands on a live neighbouring field)",
                describe_build()
            ));
        }
        let chr_id = creature.npc_param_id().unwrap_or(0);
        // The camera and the body scale come after everything that can still refuse, so a refusal
        // leaves nothing to roll back. `Session::begin` answers with a reason, never an error.
        let camera = camera::Session::begin(creature.address(), chr_id);
        possess_log(format_args!("{}", camera.log_line()));
        let moveset = Self::build_moveset(chr_id, request);
        let body_scale = Self::plan_body_scale(creature, player);
        // Possession makes the creature the lock-on subject, so `CS::ChrIns::CanTargetTeamType`
        // asks `relation[creature.team][candidate.team]`; on its own team the only opposing
        // candidate is the player's co-located body. `Charmed` inverts both halves; see
        // [`chr_ins::TEAM_TYPE_CHARMED`]. Read first, so release restores the real value.
        let original_team = creature.team_type();
        let team_written =
            original_team.is_some_and(|_| creature.set_team_type(chr_ins::TEAM_TYPE_CHARMED));
        possess_log(format_args!(
            "lock-on: creature teamType {} -> {} ({}) -- this is what makes REAL ENEMIES lockable \
             and stops the player's own co-located body from being the only candidate. \
             CanTargetTeamType dispatches through CSTeamTypeRelation[subject][candidate] with \
             {{oppose, !friendly, !self}}, and possession made the CREATURE the subject; row 15 is \
             Rival to every hostile team and Friend to the player teams, so one byte flips both. \
             Nothing else in this mod makes the body untargetable -- IsLockOnDisabled still needs \
             a SpEffect -- but the body is now the WRONG TEAM to be a candidate at all",
            original_team.map_or_else(|| "unreadable".to_owned(), |team| team.to_string()),
            chr_ins::TEAM_TYPE_CHARMED,
            if team_written {
                "written"
            } else {
                "NOT WRITTEN -- lock-on is unchanged and the body is still the only candidate"
            },
        ));
        // So the first carried frame writes a co-location line.
        fall::reset_colocation_throttle();
        let state = Possessing {
            creature,
            player,
            spawned,
            body_scale,
            thunk,
            debug_flags_offset,
            release_on_death: request.target.release_on_death,
            last_position: creature.position().unwrap_or([0.0; 3]),
            last_grounded: creature.last_grounded_position(),
            last_movement_log: None,
            last_on_ground: creature.standing_on_solid_ground().unwrap_or(false),
            frames: 0,
            camera,
            watchdog: Watchdog::new(
                // Seconds in the file, milliseconds here; clamped so a huge value cannot wrap.
                (f64::from(request.mapping.watchdog_seconds) * 1000.0).clamp(1.0, 60_000.0) as u64,
                IDLE_ANIMATION,
            ),
            moveset,
            face: FaceEdges::default(),
            pages: FaceEdges::default(),
            elapsed_ms: 0,
            started: std::time::Instant::now(),
            chr_id,
            reported_dead_input: [false; 4],
            reported_availability: None,
            reported_movement_fire: false,
            reported_buffered_press: false,
            reported_one_page: [false; 2],
            original_team,
            last_aim_log: None,
            net: netdamage::Ledger::new(),
        };
        Self::write_derived(chr_id, &state.camera, creature, state.moveset.as_ref());
        match state.moveset.as_ref() {
            Some(dispatcher) => {
                // Up with the possession, unflashed.
                Self::publish_banner(chr_id, dispatcher, None);
                possess_log(format_args!(
                    "moveset: c{chr_id:04} {}",
                    dispatcher.summary()
                ));
                // 25 of the 408 creatures in the shipped table (a Balloon Dummy, say) have no
                // attack animations; say so in words.
                if dispatcher.attack_count() == 0 {
                    possess_log(format_args!(
                        "moveset: c{chr_id:04} HAS NO ATTACK ANIMATIONS -- every move it has is \
                         locomotion, so r1/r2/l1 have nothing of their own to fire. With \
                         [mapping] unbound_inputs = \"promote\" they borrow a step from the \
                         movement list; with \"deny\" they do nothing. This is a property of the \
                         creature, not a failure: 25 of the 408 in the shipped table are like \
                         this. Movement, the camera, the HUD and release all still work."
                    ));
                }
                for hand in Hand::ALL {
                    let pages = dispatcher.pages(hand);
                    if pages > 1 {
                        possess_log(format_args!(
                            "moveset: {} attack set 1/{pages} -- the {} arrow pages {}/{} through \
                             the rest ([buttons] page_{}). er-npc-possess.derived.toml lists what \
                             each page leads with.",
                            hand.name(),
                            hand.name(),
                            hand.inputs()[0].name(),
                            hand.inputs()[1].name(),
                            hand.name(),
                        ));
                    }
                }
            }
            None => {
                // A drawn "nothing" panel, so no attacks is distinguishable from a broken panel.
                banner::publish(banner::Banner::absent(
                    chr_id,
                    crate::picker::catalog::name_of(chr_id),
                    request.buttons,
                ));
                possess_log(format_args!(
                    "moveset: c{chr_id:04} is not in the shipped table, so this character has no \
                     attacks. That is expected for a variant that owns a model but no animations \
                     of its own -- 20 of the 408 the offline sweep looked at are like that. \
                     Movement, camera, the HUD and release all still work."
                ));
            }
        }
        possess_log(format_args!(
            "possession: ChrIns=0x{:x} com=0x{real_com:x} thunk=0x{:x} camera=override player=0x{:x} \
             {provenance} spawned={} -- the body is still lock-on-ABLE in the IsLockOnDisabled \
             sense (that needs a SpEffect), but it is no longer a lock-on CANDIDATE: the team \
             write above put the worn creature on the other side of the relation table from it",
            creature.address(),
            state.thunk.vtable_address(),
            player.address(),
            match state.spawned {
                None => "no (the map placed this one)",
                Some(body) if body.despawn_on_release => "yes, and it is removed again on release",
                Some(_) => "yes, and [spawn].despawn_on_release leaves it standing",
            },
        ));
        debug_assert_eq!(state.thunk.real_com(), real_com);
        self.active = Some(state);
        PossessionOutcome::Accepted
    }
}

impl PossessionEngine for NpcPossessionEngine {
    fn possess(&mut self, request: &PossessionRequest) -> PossessionOutcome {
        if self.active.is_some() {
            return PossessionOutcome::Refused("already possessing".to_owned());
        }
        if self.pending.is_some() {
            return PossessionOutcome::Refused("a spawn is still coming up".to_owned());
        }
        let Some(player) = game::main_player() else {
            return PossessionOutcome::Refused("no local player".to_owned());
        };
        // Nothing to possess yet; see `tick_pending`.
        if request.target.mode == TargetMode::Spawn {
            return self.begin_spawn(request, player);
        }
        let (target, candidates) = game::pick_target(request.target, player);
        let Some(creature) = target else {
            return PossessionOutcome::Refused(game::describe_no_target(
                request.target.mode,
                candidates,
            ));
        };
        let provenance = format!(
            "mode={} candidates={candidates}",
            request.target.mode.name()
        );
        self.enter(creature, player, request, &provenance, None)
    }

    fn release(&mut self) -> PossessionOutcome {
        self.release_with(Reason::Hotkey)
    }

    fn tick(&mut self) {
        if self.pending.is_some() {
            self.tick_pending();
            return;
        }
        self.tick_active();
    }

    /// A spawn in flight counts as active, or `tick_engine` would reconcile to idle and the next
    /// press would start a second, untracked spawn.
    fn is_active(&self) -> bool {
        self.active.is_some() || self.pending.is_some()
    }

    /// No config reload while a spawn is coming up: the pending request is replayed when the
    /// creature becomes drivable.
    fn accepts_reload(&self) -> bool {
        self.pending.is_none()
    }

    fn shutdown(&mut self) {
        // A pending spawn's creature is real too; `release_with` leaves it in the world on this
        // thread (see `Step::DespawnCreature`).
        if self.active.is_some() || self.pending.is_some() {
            self.release_with(Reason::Shutdown);
        }
    }
}

/// A point, for a log line, or the word that says the read failed.
fn describe_point(point: Option<[f32; 3]>) -> String {
    point.map_or_else(
        || "UNREADABLE".to_owned(),
        |point| format!("({:.2}, {:.2}, {:.2})", point[0], point[1], point[2]),
    )
}

/// A scalar in metres, likewise.
fn describe_metres(value: Option<f32>) -> String {
    value.map_or_else(|| "UNREADABLE".to_owned(), |value| format!("{value:.2}"))
}

/// A physics flag, likewise.
fn describe_flag(value: Option<bool>) -> String {
    value.map_or_else(|| "UNREADABLE".to_owned(), |value| format!("{value}"))
}
