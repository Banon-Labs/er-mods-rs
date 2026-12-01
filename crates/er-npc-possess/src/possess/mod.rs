//! The possession engine.
//!
//! 1. The creature's `ComManipulator` vptr is swizzled to a copy of its vtable with `[vt+0x48]`
//!    (`UpdateAi`) no-oped ([`thunk`]), so its brain stops and its execute path is untouched.
//! 2. The creature goes into `WorldChrManDbg+0xb8 camOverrideChrIns`: camera and lock-on follow
//!    it, while identity, damage and the save stay on the real `PlayerIns`. [`crate::camera`] sizes
//!    the framing.
//! 3. The player's own body is neutered (invincible, alpha 0, silent, `debugFlags |= noAttack`)
//!    and co-located with the creature every frame through the engine's proxy drain.
//! 4. Every frame, movement intent is written into the creature's `AiIns`.
//! 5. The four face inputs fire the creature's own attacks ([`crate::moveset`]) by writing
//!    `CSChrEventModule+0x18 requestAnimationId`.
//!
//! # Not done
//!
//! * Untargetable: `IsLockOnDisabled` reads `ChrCtrl+0xc8 -> +0x8 -> +0x10 actionFlags` bit 3,
//!   re-derived every frame from SpEffects, so a raw write is undone. Instead the lock-on filter
//!   `CanTargetTeamType(subject, candidate) && candidate != subject` is inverted by writing
//!   `ChrIns+0x6c teamType = Charmed` on the worn creature. [`body_size`] is the fallback when
//!   that write does not take (an unreadable byte, or a network `TemporaryTeamType` that outranks
//!   it), so the reticle lands on the creature's head.
//! * Save suppression: [`teardown::Step::LiftSaveSuppression`] runs last and lifts nothing; the
//!   co-located `PlayerIns` really stands where the creature is, so `UpdateSafePosition` is correct.
//!   The step keeps the ordering slot.

// The offset table, the thunk emitter, the teardown ordering and the movement math are pure and
// stay ungated, so `cargo test` proves them on the host with no game running. `game` and the
// engine that drives them touch live memory through the windows-only `eldenring` bindings.
pub(crate) mod body_size;
pub(crate) mod fall;
pub(crate) mod intent;
pub(crate) mod layout;
pub(crate) mod netdamage;
pub(crate) mod teardown;
pub(crate) mod thunk;

#[cfg(windows)]
pub(crate) mod game;

#[cfg(windows)]
mod driver;

#[cfg(windows)]
pub(crate) use driver::NpcPossessionEngine;

/// The 16-byte alignment. The proxy drain loads every `FloatVector4` with `MOVAPS`
/// (`CSChrPhysicsModule::ForceSetPosition`), which `#GP`s on an unaligned address; `game` is
/// windows-only, so the invariant is asserted here.
#[cfg(test)]
mod tests {
    use er_invasion_warp_core::warp::FloatVector4;

    #[test]
    fn the_vector_handed_to_the_engine_is_sixteen_byte_aligned() {
        assert_eq!(core::mem::align_of::<FloatVector4>(), 16);
        assert_eq!(core::mem::size_of::<FloatVector4>(), 16);
        let vector = FloatVector4::new(1.0, 2.0, 3.0, 1.0);
        assert_eq!(core::ptr::from_ref(&vector) as usize % 16, 0);
    }

    /// `ChrCtrl+0x100`, `+0x110` and `CSChrPhysicsModule+0x150` (`lastGroundedPosition`, which the
    /// game itself reads with `MOVUPS`) are written through `MOVAPS` stores.
    #[test]
    fn every_vector_field_this_crate_writes_sits_on_a_sixteen_byte_boundary() {
        for offset in [
            super::layout::chr_ctrl::RAGDOLL_POSITION,
            super::layout::chr_ctrl::RAGDOLL_ROTATION,
            super::layout::chr_physics_module::LAST_GROUNDED_POSITION,
        ] {
            assert_eq!(offset % 16, 0, "{offset:#x}");
        }
    }
}
