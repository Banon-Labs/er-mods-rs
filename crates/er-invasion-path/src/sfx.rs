//! Spawning the game's own visual effects at world positions.
//!
//! Unlike the imgui overlay, an FXR spawned through the engine's SFX manager is a real effect in
//! the world, with correct depth and lighting.
//!
//! # This is the one thing here that changes the game
//!
//! The rest of this crate reads; this spawns real engine objects, which is why `marker_fxr_id`
//! defaults to zero. The effects were seen to be local-only with one other player present (see
//! `marker_selfcheck` in `lib.rs`).
//!
//! The `FUN_`/instruction addresses quoted in comments are 1.16.2 dump addresses, where this was
//! reversed. The rva constants are 2.7.2.0 rvas, the build the DLL runs on.

#![cfg(windows)]

/// `GLOBAL_CSSfx` (1.16.2 `0x143d839b8`).
const GLOBAL_CSSFX_RVA: u32 = 0x3d8_aa48;

/// A world transform with no rotation and no scale, positioned at `position`.
///
/// Row-major with the translation in row 3, the layout of `CSCam`'s camera-to-world matrix and of
/// the 0x40-byte spawn-location list `CS::ChrIns::SpawnOneShotSfx` walks. Identity rotation keeps
/// markers from twitching as the route is recomputed.
fn transform_at(position: [f32; 3]) -> WorldTransform {
    WorldTransform([
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        position[0],
        position[1],
        position[2],
        1.0,
    ])
}

/// The spawn transform, 16-byte aligned, because the engine loads it with `MOVAPS`.
///
/// `SpawnFfxInstance` forwards the pointer to `FUN_141c9eeb0`, whose first act is to transpose the
/// matrix in place:
///
/// ```text
/// 141c9eeb9  MOV    RAX, qword ptr [RSP + 0xb0]      ; <- this pointer
/// 141c9eedb  MOVAPS XMM4, xmmword ptr [RAX]
/// 141c9eede  MOVAPS XMM2, xmmword ptr [RAX + 0x20]
/// 141c9eee5  SHUFPS XMM3, xmmword ptr [RAX + 0x10], 0x44
/// 141c9eeed  SHUFPS XMM1, xmmword ptr [RAX + 0x30], 0x44
/// ```
///
/// `MOVAPS` and a memory-operand `SHUFPS` both fault on an address that is not a multiple of 16.
/// A bare `[f32; 16]` local has alignment 4; on 2026-08-26 one landed misaligned and the game died
/// inside the first marker self-check spawn with no log line.
#[repr(C, align(16))]
struct WorldTransform([f32; 16]);

/// Resolve a 2.7.2.0 game function rva, `None` on any other build: these are transmuted into
/// function pointers and called.
fn function(rva: u32) -> Option<usize> {
    let module_base = er_game_base::mem::game_module_base().ok()?;
    er_game_base::game_build::resolve_game_address(module_base + rva as usize, "invasion-path sfx")
}

/// Bytes of `UnkSfxCtrlStruct`, the control block `SpawnFfxInstance` writes into.
///
/// Ghidra lays it out as `0x30 + 0x3d8 = 0x408`, and `FUN_140d929f0`'s own stack spaces two of
/// them `0x838 - 0x428 = 0x410` apart -- while `FUN_1420b6ac0` is handed a `0x3e0` block starting
/// at `+0x30`, i.e. through `0x410`. Over-allocated and zeroed so the engine cannot write past the
/// end.
const CTRL_BYTES: usize = 0x440;

/// `CS::CSSfxImp::SpawnFfxInstance` -- RVA `0xd98720` (1.16.2 `0xd95280`). Called directly: the
/// fire-and-forget wrapper `FUN_140d929f0` discards the control block, and without it the effect
/// can never be removed.
const SPAWN_FFX_INSTANCE_RVA: u32 = 0xd9_8720;

/// `FUN_1420b6370(ctrl) -> bool` -- the engine's own liveness check, two levels deep: the instance
/// pointer at `ctrl+0x08` must be non-null and `FUN_1420b6280` must report that instance still
/// alive. A non-null `ctrl+0x08` alone passes for an effect that has already finished. The
/// engine's sign cleanup calls this before deciding anything. 2.7.2.0 `0x1420b9910`.
const CTRL_IS_ALIVE_RVA: u32 = 0x20b_9910;

/// `FUN_1420b6ac0(ctrl, params, len, arg4)` -- push the parameter block to the live instance.
/// 2.7.2.0 `0x1420ba060`.
const CTRL_PUSH_PARAMS_RVA: u32 = 0x20b_a060;
/// `FUN_1420b63c0(ctrl)` -- finalise: acts on the instance at `ctrl+0x08` if there is one.
/// 2.7.2.0 `0x1420b9960`.
const CTRL_FINALISE_RVA: u32 = 0x20b_9960;
/// `FUN_141c92f30(ctrl + 0x20)` -- tear down the control's second sub-object. 2.7.2.0
/// `0x141c96490`, a three-byte `ret 0` leaf: callable, never hooked.
const CTRL_SUBOBJECT_RELEASE_RVA: u32 = 0x1c9_6490;
/// `FUN_1420b5c40(ctrl)` -- unlink the control from the instance's observer list. Not a kill:
/// it only unregisters, so the stop has to happen first. 2.7.2.0 `0x1420b91e0`.
const CTRL_UNLINK_RVA: u32 = 0x20b_91e0;

/// Offsets inside the control block, all from the pointer handed to `SpawnFfxInstance` as its
/// out-parameter. The sign code this recipe came from reaches them through
/// `FXHGSfxCtrl_Sign.super_FXHGSfxCtrl.field2_0x10`, so its printed offsets are `0x10` lower.
mod ctrl {
    /// Sub-object released during teardown.
    pub(super) const SUBOBJECT: usize = 0x20;
    /// Start of the parameter block.
    pub(super) const PARAMS: usize = 0x30;
    /// Length of that block, as `FUN_1420b6ac0` is told.
    pub(super) const PARAMS_LEN: i32 = 0x3e0;
    /// The stop flag (block offset `0x3d4`), one byte below the auto-release flag at `0x405` that
    /// `FUN_141c93450` sets. Setting that one instead hands the effect to the engine and it can
    /// never be removed.
    pub(super) const STOP_FLAG: usize = 0x404;
    /// Three fields the sign teardown clears before pushing (block `0x18`/`0x20`/`0x28`).
    pub(super) const CLEARED: [usize; 3] = [0x48, 0x50, 0x58];
}

type SpawnInstanceFn = unsafe extern "C" fn(
    usize,
    *mut u8,
    *const u32,
    *const WorldTransform,
    u64,
    i32,
    i16,
    i16,
    i32,
) -> *mut u8;
type CtrlPushFn = unsafe extern "C" fn(*mut u8, *mut u8, i32, usize) -> u64;
type CtrlAliveFn = unsafe extern "C" fn(*mut u8) -> u64;
type CtrlVoidFn = unsafe extern "C" fn(*mut u8);

/// The three trailing arguments `SpawnFfxInstance` forwards to `FUN_140d94af0`, which builds the
/// FXR's external value table.
///
/// `FUN_140d94af0` (RVA `0xd94af0`) builds nine entries with keys
/// `{0, 1, 2, 1000, 2000, 2100, 2200, 3000, 10000}` — key 1 is the current hour and key 2 the
/// wetness from the active `WEATHER_PARAM`; the three arguments below land on three other keys:
///
/// | field | spawn arg | external value |
/// |---|---|---|
/// | `a` | `param_7`, `i16` | 2100 |
/// | `b` | `param_8`, `i16` | 2000 |
/// | `c` | `param_9`, `i32` | 2200 |
///
/// So they change an effect's appearance if and only if that FXR wired a node to one of those
/// external values. `-1` is what the engine passes for a one-shot, and is the default.
///
/// A table with arbitrary keys can be built with `FUN_1420b7840`/`FUN_1420b7c20` and handed to
/// `FUN_141c9ee60` directly, bypassing `FUN_140d94af0` — still bounded by what the FXR references.
#[derive(Clone, Copy)]
pub(crate) struct SpawnVariant {
    pub(crate) a: i16,
    pub(crate) b: i16,
    pub(crate) c: i32,
}

/// Boxed and 16-byte aligned: the engine writes a `FloatMatrix4x4` worth of state through it, and
/// it must not move once the instance points back at it through the observer list
/// `FUN_1420b5c40` unlinks from.
#[repr(C, align(16))]
struct CtrlBlock([u8; CTRL_BYTES]);

/// A spawned effect, kept so it can be removed again.
pub(crate) struct Marker {
    ctrl: Box<CtrlBlock>,
    /// Whether the engine bound an instance when this was spawned. False means the id was
    /// rejected or is not resident -- not that the effect is invisible.
    bound_at_spawn: bool,
}

impl Marker {
    pub(crate) fn bound(&self) -> bool {
        self.bound_at_spawn
    }

    fn field(&mut self, offset: usize) -> *mut u8 {
        // SAFETY: every offset used is inside CTRL_BYTES, checked by the const assertion below.
        unsafe { self.ctrl.0.as_mut_ptr().add(offset) }
    }
}

const _: () = {
    assert!(ctrl::STOP_FLAG < CTRL_BYTES);
    assert!(ctrl::PARAMS + ctrl::PARAMS_LEN as usize <= CTRL_BYTES);
};

/// Spawn an effect and keep the handle, so it can be despawned later.
///
/// # Safety
///
/// Must be called on the game thread.
pub(crate) unsafe fn spawn_tracked(
    fxr_id: u32,
    position: [f32; 3],
    variant: SpawnVariant,
) -> Option<Marker> {
    if fxr_id == 0 || !position.iter().all(|axis| axis.is_finite()) {
        return None;
    }
    // SAFETY: game thread; a fault-tolerant read of one global.
    let singleton = unsafe { sfx_singleton() }?;
    let spawn = function(SPAWN_FFX_INSTANCE_RVA)?;
    // SAFETY: a validated address inside the game image.
    let spawn: SpawnInstanceFn = unsafe { std::mem::transmute::<usize, SpawnInstanceFn>(spawn) };

    let mut marker = Marker {
        ctrl: Box::new(CtrlBlock([0u8; CTRL_BYTES])),
        bound_at_spawn: false,
    };
    let transform = transform_at(position);
    let id = fxr_id;
    // SAFETY: the callee constructs the block it is given before writing to it, and the trailing
    // arguments are the ones the engine's own call site passes for a one-shot.
    unsafe {
        spawn(
            singleton,
            marker.ctrl.0.as_mut_ptr(),
            &raw const id,
            &raw const transform,
            0,
            8,
            variant.a,
            variant.b,
            variant.c,
        );
    }
    // `FUN_1420dda60` returns 0 and spawns nothing for an id that is unresolvable or not resident,
    // which looks the same as an invisible effect unless the control block is asked.
    marker.bound_at_spawn = unsafe { ctrl_is_alive(marker.field(0)) };
    Some(marker)
}

/// Ask the engine whether a control block still has a live instance ([`CTRL_IS_ALIVE_RVA`]).
///
/// # Safety
///
/// Must be called on the game thread with a constructed control block.
unsafe fn ctrl_is_alive(ctrl: *mut u8) -> bool {
    let Some(is_alive) = function(CTRL_IS_ALIVE_RVA) else {
        return false;
    };
    // SAFETY: a validated address in the game image.
    let is_alive: CtrlAliveFn = unsafe { std::mem::transmute::<usize, CtrlAliveFn>(is_alive) };
    // SAFETY: the block was constructed by `SpawnFfxInstance`.
    (unsafe { is_alive(ctrl) } & 0xff) != 0
}

/// Remove a spawned effect, following the sequence `CS::SosSignMan` uses for summon signs.
///
/// # Safety
///
/// Must be called on the game thread, with a marker this module spawned.
pub(crate) unsafe fn despawn(mut marker: Marker) {
    let (Some(push), Some(finalise), Some(subobject), Some(unlink)) = (
        function(CTRL_PUSH_PARAMS_RVA),
        function(CTRL_FINALISE_RVA),
        function(CTRL_SUBOBJECT_RELEASE_RVA),
        function(CTRL_UNLINK_RVA),
    ) else {
        return;
    };
    // SAFETY: four validated addresses inside the game image.
    let (push, finalise, subobject, unlink): (CtrlPushFn, CtrlVoidFn, CtrlVoidFn, CtrlVoidFn) = unsafe {
        (
            std::mem::transmute::<usize, CtrlPushFn>(push),
            std::mem::transmute::<usize, CtrlVoidFn>(finalise),
            std::mem::transmute::<usize, CtrlVoidFn>(subobject),
            std::mem::transmute::<usize, CtrlVoidFn>(unlink),
        )
    };

    // A held marker's effect can finish on its own, and pushing parameters into a finished
    // instance crashed a live session on 2026-08-25. If the predicate cannot be resolved this is
    // false and the instance is leaked, which is only cosmetic.
    // SAFETY: game thread; our own constructed block.
    let alive = unsafe { ctrl_is_alive(marker.field(0)) };
    if alive {
        // SAFETY: every write below is inside our own zeroed block, at offsets the const
        // assertion above bounds.
        unsafe {
            marker.field(ctrl::STOP_FLAG).write(1);
            for offset in ctrl::CLEARED {
                marker.field(offset).cast::<u64>().write(0);
            }
        }
        let base = marker.field(0);
        let params = marker.field(ctrl::PARAMS);
        // SAFETY: the block is constructed and still bound to a live instance.
        unsafe {
            push(base, params, ctrl::PARAMS_LEN, 0);
            finalise(base);
        }
    }
    let base = marker.field(0);
    let subobject_ptr = marker.field(ctrl::SUBOBJECT);
    // SAFETY: teardown of our own block, in the order the engine's own sign cleanup uses.
    unsafe {
        subobject(subobject_ptr);
        unlink(base);
    }
}

/// The `CSSfxImp` singleton, or `None` before it exists.
///
/// # Safety
///
/// Must be called on the game thread.
unsafe fn sfx_singleton() -> Option<usize> {
    let module_base = er_game_base::mem::game_module_base().ok()?;
    // SAFETY: fault-tolerant read; None rather than a fault if the page is not mapped.
    // `game_data_addr` answers 0 on any build but 2.7.2.0: a stale `.data` slot reads back as a
    // plausible pointer the heap-alignment screen cannot reject.
    let singleton = unsafe {
        er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
            module_base,
            GLOBAL_CSSFX_RVA as usize,
            "GLOBAL_CSSFX_RVA",
        ))
    }?;
    // SAFETY: a plausibility screen on the raw value; reads nothing through the pointer.
    (singleton != 0 && unsafe { er_game_base::mem::is_heap_aligned_ptr(singleton) })
        .then_some(singleton)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_offset_lands_inside_the_block_we_allocate() {
        const {
            assert!(ctrl::SUBOBJECT < CTRL_BYTES);
            assert!(ctrl::STOP_FLAG < CTRL_BYTES);
            assert!(ctrl::PARAMS + ctrl::PARAMS_LEN as usize <= CTRL_BYTES);
            let mut index = 0;
            while index < ctrl::CLEARED.len() {
                assert!(ctrl::CLEARED[index] + 8 <= CTRL_BYTES);
                index += 1;
            }
        }
    }

    #[test]
    fn the_stop_flag_is_not_the_auto_release_flag() {
        const AUTO_RELEASE_FLAG: usize = 0x405;
        assert_eq!(ctrl::STOP_FLAG + 1, AUTO_RELEASE_FLAG);
    }

    #[test]
    fn the_control_block_is_aligned_for_the_matrix_the_engine_writes_through_it() {
        assert_eq!(align_of::<CtrlBlock>(), 16);
        assert_eq!(size_of::<CtrlBlock>(), CTRL_BYTES);
    }

    #[test]
    fn a_transform_carries_the_position_in_row_three_and_is_otherwise_identity() {
        let transform = transform_at([10.0, -2.5, 7.0]);
        assert_eq!(&transform.0[12..15], &[10.0, -2.5, 7.0]);
        assert_eq!(transform.0[15], 1.0);
        assert_eq!(&transform.0[0..4], &[1.0, 0.0, 0.0, 0.0]);
        assert_eq!(&transform.0[4..8], &[0.0, 1.0, 0.0, 0.0]);
        assert_eq!(&transform.0[8..12], &[0.0, 0.0, 1.0, 0.0]);
    }

    #[test]
    fn a_transform_is_the_sixteen_floats_the_engine_reads() {
        assert_eq!(size_of::<WorldTransform>(), 0x40);
    }

    #[test]
    fn the_transform_is_aligned_for_the_movaps_the_engine_loads_it_with() {
        assert_eq!(align_of::<WorldTransform>(), 16);
        let transform = transform_at([0.0, 0.0, 0.0]);
        assert_eq!((&raw const transform).addr() % 16, 0);
    }
}
