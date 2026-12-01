//! Every touch of live game memory the engine makes, and nothing that decides anything.
//!
//! An address or `FUN_`/`DAT_` name here is from the 1.16.2 dump unless labelled with another
//! build; the one function address it calls is 2.7.2.0.
//!
//! Every lever is a field write except [`PLAY_ANIMATION_BY_BEHAVIOR_NAME_RVA`]: `EnableInvincible`'s
//! whole body is `chrFlags1c5 = (chrFlags1c5 & 0xef) | (state << 4)`, `SetDisableFallDamage`'s is
//! `MOV [RCX+0x1B],DL; RET`, the move is the engine's per-frame proxy drain, and firing an attack
//! is a write to `CSChrEventModule+0x18`. `WorldChrMan` and `WorldChrManDbg` come from
//! `FromStatic`, resolved by name through the game's DLRF reflection data, so no RVA.
//!
//! Reads go through `er_game_base::mem::safe_read_*` (`ReadProcessMemory` on the current process),
//! so a broken pointer chain answers `None`; every write first reads its address and skips when the
//! read fails.

use eldenring::cs::{
    CSChrActionRequestModule, CSChrBehaviorModule, CSChrDataModule, CSChrEventModule,
    CSChrPhysicsModule, CSChrTimeActModule, CSChrTimeActModuleAnim, ChrCtrl as CsChrCtrl,
    ChrIns as CsChrIns, ChrInsModuleContainer, ChrSet, ChrType, WorldChrMan, WorldChrManDbg,
};
use er_game_base::mem::{
    game_rva_named, is_heap_aligned_ptr, safe_read_f32, safe_read_i32, safe_read_u8, safe_read_u16,
    safe_read_usize,
};
use fromsoftware_shared::FromStatic;

use crate::possess::fall::{self, FallState};
use crate::possess::intent::{IntentWrite, Stick};
use crate::possess::layout::packet15_receive;
use crate::possess::layout::{
    ai_ins, ai_path_data, chr_action_request_module, chr_behavior_module, chr_ctrl,
    chr_ctrl_modifier, chr_data_module, chr_event_module, chr_ins, chr_physics_module,
    chr_time_act_module, com_think_owner, manipulator, modules, world_chr_man_dbg,
};
use crate::possess::netdamage;
use crate::settings::{TargetMode, TargetSettings};

/// One frame of the creature's TimeAct queue, built only from an entry the engine pushed this
/// frame (see [`Chr::current_anim_frame`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AnimFrame {
    /// `animQueue[readIdx].animId`.
    pub(crate) animation: i32,
    /// `localTime`, seconds into the clip. `None` when it did not read or was not finite.
    pub(crate) local_time: Option<f32>,
    /// `animLength`, how long the clip runs. `None` when it did not read, was not finite, or was
    /// not positive -- a zero length would make every clip look finished.
    pub(crate) anim_length: Option<f32>,
}

/// Compile-time cross-check of this crate's reverse engineering against `fromsoftware-rs`'s
/// independently derived structs. Fields it spells `unkNNN` (`ChrCtrl+0x100/+0x110/+0x3b0`,
/// `CSChrPhysicsModule+0x150`) cannot be checked and are marked RE-only in `layout`.
const _: () = {
    assert!(core::mem::offset_of!(CsChrIns, chr_ctrl) == chr_ins::CHR_CTRL);
    assert!(core::mem::offset_of!(CsChrIns, team_type) == chr_ins::TEAM_TYPE);
    assert!(
        core::mem::offset_of!(CsChrIns, lock_on_target_position) == chr_ins::LOCK_ON_TARGET_POS
    );
    assert!(core::mem::offset_of!(CsChrIns, modules) == chr_ins::MODULES);
    assert!(core::mem::offset_of!(CsChrIns, chr_flags1c5) == chr_ins::CHR_FLAGS_1C5);
    assert!(core::mem::offset_of!(CsChrIns, chr_flags1c8) == chr_ins::CHR_FLAGS_1C8);
    assert!(
        core::mem::offset_of!(CsChrIns, tint_alpha_multiplier) == chr_ins::TINT_ALPHA_MULTIPLIER
    );
    assert!(
        core::mem::offset_of!(CsChrIns, tint_alpha_multiplier_modifier)
            == chr_ins::TINT_ALPHA_MULTIPLIER_MODIFIER
    );
    // The mirror models the 1.17 (and 2.7.2.0) `debugFlags` position since upstream `b080915`.
    assert!(core::mem::offset_of!(CsChrIns, debug_flags) == chr_ins::DEBUG_FLAGS);
    assert!(core::mem::offset_of!(CsChrCtrl, owner) == chr_ctrl::OWNER);
    assert!(core::mem::offset_of!(CsChrCtrl, manipulator) == chr_ctrl::MANIPULATOR);
    assert!(core::mem::offset_of!(CsChrCtrl, modifier) == chr_ctrl::MODIFIER);
    assert!(core::mem::offset_of!(CsChrCtrl, chr_proxy_flags) == chr_ctrl::CHR_PROXY_FLAGS);
    assert!(core::mem::offset_of!(ChrInsModuleContainer, data) == modules::DATA);
    assert!(core::mem::offset_of!(ChrInsModuleContainer, physics) == modules::PHYSICS);
    assert!(core::mem::offset_of!(ChrInsModuleContainer, time_act) == modules::TIME_ACT);
    assert!(core::mem::offset_of!(ChrInsModuleContainer, behavior) == modules::BEHAVIOR);
    assert!(core::mem::offset_of!(ChrInsModuleContainer, event) == modules::EVENT);
    assert!(
        core::mem::offset_of!(ChrInsModuleContainer, action_request) == modules::ACTION_REQUEST
    );
    assert!(
        core::mem::offset_of!(CSChrActionRequestModule, tae_cancels)
            == chr_action_request_module::TAE_CANCELS
    );
    assert!(
        core::mem::offset_of!(CSChrEventModule, request_animation_id)
            == chr_event_module::REQUEST_ANIMATION_ID
    );
    assert!(
        core::mem::offset_of!(CSChrTimeActModule, anim_queue) == chr_time_act_module::ANIM_QUEUE
    );
    assert!(core::mem::offset_of!(CSChrTimeActModule, read_idx) == chr_time_act_module::READ_IDX);
    assert!(core::mem::offset_of!(CSChrTimeActModule, write_idx) == chr_time_act_module::WRITE_IDX);
    assert!(
        core::mem::offset_of!(CSChrTimeActModuleAnim, anim_length)
            == chr_time_act_module::ANIM_LENGTH
    );
    assert!(core::mem::size_of::<CSChrTimeActModuleAnim>() == chr_time_act_module::ANIM_STRIDE);
    // Upstream keeps `localTime` private (`play_time2`), so it is pinned against the public
    // `anim_length` neighbour instead.
    assert!(
        chr_time_act_module::ANIM_LENGTH == chr_time_act_module::ANIM_LOCAL_TIME + size_of::<f32>()
    );
    assert!(
        core::mem::offset_of!(CSChrBehaviorModule, root_motion) == chr_behavior_module::ROOT_MOTION
    );
    assert!(core::mem::offset_of!(CSChrDataModule, hp) == chr_data_module::HP);
    assert!(core::mem::offset_of!(CSChrPhysicsModule, position) == chr_physics_module::POSITION);
    assert!(
        core::mem::offset_of!(CSChrPhysicsModule, standing_on_solid_ground)
            == chr_physics_module::STANDING_ON_SOLID_GROUND
    );
    // Not upstream's `orientation_euler` (`+0x2d0`, really `initData.initialOrientation`); see
    // `Q_INTERPOLATED_ORIENTATION`.
    assert!(
        core::mem::offset_of!(CSChrPhysicsModule, interpolated_orientation)
            == chr_physics_module::Q_INTERPOLATED_ORIENTATION
    );
    assert!(
        core::mem::offset_of!(WorldChrManDbg, cam_override_chr_ins)
            == world_chr_man_dbg::CAM_OVERRIDE_CHR_INS
    );
};

/// `CS::PlayAnimationByBehaviorName`, 2.7.2.0 RVA; the only game function address this crate
/// resolves.
///
/// The `W_Event%04d` field write reaches 4,667 of the 6,921 shipped moves; this reaches the rest,
/// almost all the 2,252 dodges, which are spelled `W_Step` with no `W_Event` name. The function is
/// 80 bytes, byte-identical to its 1.16.2 counterpart. [`game_rva_named`] refuses it on any build
/// but 2.7.2.0.
const PLAY_ANIMATION_BY_BEHAVIOR_NAME_RVA: u32 = 0x00c1_5f70;

/// `void PlayAnimationByBehaviorName(hkbCharacter** slot, const wchar_t* name)`.
///
/// The first argument points at the slot, not the character (the function opens with
/// `CMP qword ptr [RCX],0x0` and later `MOV RCX,[RBX]`); Ghidra's `hkbCharacter*` typing is wrong.
type PlayAnimationByBehaviorNameFn = unsafe extern "system" fn(*mut usize, *const u16);

/// A `FloatVector4` in the engine's layout, `align(16)` because `ForceSetPosition` loads its
/// argument with `MOVAPS`, which `#GP`s on an unaligned address. `er-invasion-warp-core` carries
/// the alignment test.
pub(crate) use er_invasion_warp_core::warp::FloatVector4;

/// Read all four floats of a `FloatVector4`.
///
/// `[vt+0x50]` computes `w` as `dot(direction, modelMatrix.row4)` (the translation row), so it
/// changes as the creature walks; that is the engine's own value.
fn read_vec4(at: usize) -> Option<[f32; 4]> {
    let [x, y, z] = read_vec3(at)?;
    let w = unsafe { safe_read_f32(at + 12) }?;
    w.is_finite().then_some([x, y, z, w])
}

/// Read three floats as a position. `None` when the address will not read.
fn read_vec3(at: usize) -> Option<[f32; 3]> {
    let x = unsafe { safe_read_f32(at) }?;
    let y = unsafe { safe_read_f32(at + 4) }?;
    let z = unsafe { safe_read_f32(at + 8) }?;
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some([x, y, z])
}

/// Write a `u32`, but only after proving the address reads.
fn write_u32(at: usize, value: u32) -> bool {
    if unsafe { safe_read_i32(at) }.is_none() {
        return false;
    }
    unsafe { (at as *mut u32).write(value) };
    true
}

/// Write a signed 32-bit field (`AiIns.turnTarget`'s `TARGET_SELF` is `-1`), but only after
/// proving the address reads.
fn write_i32(at: usize, value: i32) -> bool {
    if unsafe { safe_read_i32(at) }.is_none() {
        return false;
    }
    unsafe { (at as *mut i32).write(value) };
    true
}

/// Write a byte, but only after proving the address reads.
fn write_u8(at: usize, value: u8) -> bool {
    if unsafe { safe_read_u8(at) }.is_none() {
        return false;
    }
    unsafe { (at as *mut u8).write(value) };
    true
}

/// Read-modify-write one flag byte.
fn set_bits_u8(at: usize, set: u8, clear: u8) -> bool {
    let Some(current) = (unsafe { safe_read_u8(at) }) else {
        return false;
    };
    write_u8(at, (current | set) & !clear)
}

/// Write an `f32`, but only after proving the address reads.
fn write_f32(at: usize, value: f32) -> bool {
    if unsafe { safe_read_f32(at) }.is_none() {
        return false;
    }
    unsafe { (at as *mut f32).write(value) };
    true
}

/// Write a 16-byte vector, after proving both halves read.
fn write_vec4(at: usize, value: FloatVector4) -> bool {
    if unsafe { safe_read_usize(at) }.is_none() || unsafe { safe_read_usize(at + 8) }.is_none() {
        return false;
    }
    // The address is a field of a 16-aligned game struct at a 16-aligned offset, so this is a
    // sound aligned store; `FloatVector4` is `repr(C, align(16))` for the same reason.
    unsafe { (at as *mut FloatVector4).write(value) };
    true
}

/// One live `ChrIns`, by address rather than reference, because it can despawn between frames.
/// Every accessor re-walks the pointer chain and answers `None` when a link has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chr(usize);

impl Chr {
    pub(crate) const fn new(address: usize) -> Self {
        Self(address)
    }

    pub(crate) const fn address(self) -> usize {
        self.0
    }

    /// The `ChrCtrl`, verified to point back at this `ChrIns`.
    pub(crate) fn chr_ctrl(self) -> Option<usize> {
        let ctrl = unsafe { safe_read_usize(self.0 + chr_ins::CHR_CTRL) }?;
        if !unsafe { is_heap_aligned_ptr(ctrl) } {
            return None;
        }
        let owner = unsafe { safe_read_usize(ctrl + chr_ctrl::OWNER) }?;
        (owner == self.0).then_some(ctrl)
    }

    fn module(self, slot: usize) -> Option<usize> {
        let container = unsafe { safe_read_usize(self.0 + chr_ins::MODULES) }?;
        if !unsafe { is_heap_aligned_ptr(container) } {
            return None;
        }
        let module = unsafe { safe_read_usize(container + slot) }?;
        unsafe { is_heap_aligned_ptr(module) }.then_some(module)
    }

    fn physics(self) -> Option<usize> {
        self.module(modules::PHYSICS)
    }

    /// Physics-space position, the field `ForceSetPosition` writes.
    pub(crate) fn position(self) -> Option<[f32; 3]> {
        read_vec3(self.physics()? + chr_physics_module::POSITION)
    }

    /// Heading in radians from the live orientation quaternion
    /// ([`chr_physics_module::Q_INTERPOLATED_ORIENTATION`]). `None` when the bytes are not a unit
    /// quaternion.
    pub(crate) fn yaw(self) -> Option<f32> {
        let at = self.physics()? + chr_physics_module::Q_INTERPOLATED_ORIENTATION;
        let x = unsafe { safe_read_f32(at) }?;
        let y = unsafe { safe_read_f32(at + 4) }?;
        let z = unsafe { safe_read_f32(at + 8) }?;
        let w = unsafe { safe_read_f32(at + 12) }?;
        crate::possess::intent::yaw_of_quaternion([x, y, z, w])
    }

    /// The engine-maintained last position this character was standing on.
    pub(crate) fn last_grounded_position(self) -> Option<[f32; 3]> {
        read_vec3(self.physics()? + chr_physics_module::LAST_GROUNDED_POSITION)
    }

    /// Is it on solid ground right now? The field `ChrIns::IsStandingOnSolidGround` reads.
    pub(crate) fn standing_on_solid_ground(self) -> Option<bool> {
        let at = self.physics()? + chr_physics_module::STANDING_ON_SOLID_GROUND;
        unsafe { safe_read_u8(at) }.map(|byte| byte != 0)
    }

    /// Current HP, from `CSChrDataModule+0x138`.
    pub(crate) fn hp(self) -> Option<i32> {
        let data = self.module(modules::DATA)?;
        unsafe { safe_read_i32(data + chr_data_module::HP) }
    }

    /// Fire an animation by writing `requestAnimationId` (see [`chr_event_module`]).
    ///
    /// Returns whether the store landed, not whether the animation played: an id the graph does not
    /// consume resolves cleanly and does nothing, which the offline fireability gate and the
    /// watchdog cover.
    pub(crate) fn request_animation(self, animation: i32) -> bool {
        let Some(event) = self.module(modules::EVENT) else {
            return false;
        };
        write_u32(
            event + chr_event_module::REQUEST_ANIMATION_ID,
            animation as u32,
        )
    }

    /// Is a request still waiting to be consumed? The field holds one id, so a second write before
    /// `Update` discards the first.
    pub(crate) fn animation_request_pending(self) -> bool {
        let Some(event) = self.module(modules::EVENT) else {
            return false;
        };
        unsafe { safe_read_i32(event + chr_event_module::REQUEST_ANIMATION_ID) }
            .is_some_and(|pending| pending != -1)
    }

    /// What the creature is animating this frame, or `None` when it is animating nothing.
    ///
    /// `None` is a real answer and not a failure. `CS::ChrIns::PreBehaviorSafe` calls
    /// `ResetAnimQueque` (`readIdx = writeIdx`) once per frame and `RunTaeAndUpdateAnimQueue`
    /// pushes one entry per animation actually driven, advancing `writeIdx`; so an equal pair
    /// means nothing was driven and the entry sitting at `readIdx` belongs to an earlier frame.
    ///
    /// Reading it anyway is the bug this function was rewritten to remove. In the 2026-09-02 run
    /// a possessed c4604 kept answering "3000" long after that swing had ended, so every press for
    /// five and a half minutes was buffered as mid-attack and dropped. The stale value does not
    /// fail open; it fails permanently closed, which is indistinguishable from the mod not
    /// working.
    pub(crate) fn current_anim_frame(self) -> Option<AnimFrame> {
        let time_act = self.module(modules::TIME_ACT)?;
        let read = unsafe { safe_read_i32(time_act + chr_time_act_module::READ_IDX) }?;
        let write = unsafe { safe_read_i32(time_act + chr_time_act_module::WRITE_IDX) }?;
        if read == write {
            // Nothing was driven this frame.
            return None;
        }
        let index = u32::try_from(read).ok()?;
        if index >= chr_time_act_module::ANIM_QUEUE_LEN {
            // The engine wraps the cursor itself, so out of range means a bad pointer chain.
            return None;
        }
        let entry = time_act
            + chr_time_act_module::ANIM_QUEUE
            + (index as usize) * chr_time_act_module::ANIM_STRIDE;
        Some(AnimFrame {
            animation: unsafe { safe_read_i32(entry) }?,
            local_time: unsafe { safe_read_f32(entry + chr_time_act_module::ANIM_LOCAL_TIME) }
                .filter(|value| value.is_finite()),
            anim_length: unsafe { safe_read_f32(entry + chr_time_act_module::ANIM_LENGTH) }
                .filter(|value| value.is_finite() && *value > 0.0),
        })
    }

    /// Did the animation request this crate wrote actually get dispatched?
    ///
    /// `CS::CSChrEventModule::Update` clears bit 0 of `+0x24` at entry
    /// (`and dword [rcx+0x24], 0xfffffffe`, 1.16.2 `0x14043a597`) and sets it only on the branch
    /// that reaches the behaviour world (`or dword [rdi+0x24], 1`, unique in `eldenring-deobf.bin`
    /// at `0x14043a688` and in `eldenring-deobf-1.17.bin` at `0x14043abe8`). A clear bit after a
    /// write means one of `Update`'s four gates dropped it.
    pub(crate) fn animation_request_dispatched(self) -> bool {
        let Some(event) = self.module(modules::EVENT) else {
            return false;
        };
        unsafe { safe_read_i32(event + chr_event_module::DISPATCH_FLAGS) }
            .is_some_and(|flags| flags as u32 & chr_event_module::DISPATCHED != 0)
    }

    /// May the animation being played be cancelled into another attack right now?
    ///
    /// The same two tests `CS::CSAiFunc::IsEnableCancelAttack` applies. `None` means the module
    /// chain did not read, distinct from "no" (see [`crate::moveset::chain`]).
    ///
    /// One frame late: the possession ticks in `CSTaskGroupIndex::FrameBegin`, before
    /// `PreBehaviorSafe` clears the bits and the TimeAct events re-set them, so this reads the
    /// previous frame's window (16 ms on a median window of 800 ms).
    pub(crate) fn attack_cancel_allowed(self) -> Option<bool> {
        let module = self.module(modules::ACTION_REQUEST)?;
        // No `safe_read_u32` in `er_game_base::mem`; the cast keeps the bits.
        let flags =
            unsafe { safe_read_i32(module + chr_action_request_module::TAE_CANCELS) }? as u32;
        Some(
            flags & chr_action_request_module::CANCEL_ATTACK != 0
                && flags & chr_action_request_module::CANCEL_DISABLE == 0,
        )
    }

    /// The creature's `hkbCharacter`, by the two loads [`chr_behavior_module`] documents.
    fn hkb_character(self) -> Option<usize> {
        let behavior = self.module(modules::BEHAVIOR)?;
        let owner = unsafe { safe_read_usize(behavior + chr_behavior_module::HKB_OWNER) }?;
        if !unsafe { is_heap_aligned_ptr(owner) } {
            return None;
        }
        let character = unsafe { safe_read_usize(owner + chr_behavior_module::HKB_CHARACTER) }?;
        unsafe { is_heap_aligned_ptr(character) }.then_some(character)
    }

    /// Fire an animation by name -- the fallback for ids the field write cannot spell.
    ///
    /// `requestAnimationId` can only spell `W_Event%04d`, and e.g. c2120's dodges exist only as
    /// `W_Step6000`..`W_Step6011`. This passes the graph's own name (`<prefix><id>` at `%04d`) to
    /// `PlayAnimationByBehaviorName`, which reaches the same `fireHkbEvent_C`. Returns `false` when
    /// the address does not resolve for the running build.
    pub(crate) fn play_animation_by_name(self, name: &[u16]) -> bool {
        debug_assert_eq!(
            name.last(),
            Some(&0),
            "the game expects a NUL-terminated wide string"
        );
        let Some(mut character) = self.hkb_character() else {
            return false;
        };
        let Ok(address) = game_rva_named(
            PLAY_ANIMATION_BY_BEHAVIOR_NAME_RVA,
            "PLAY_ANIMATION_BY_BEHAVIOR_NAME_RVA",
        ) else {
            return false;
        };
        // Safety: the address was resolved for the running build above, and the signature comes
        // from the function's disassembly: `CMP qword ptr [RCX],0x0` makes the first argument a
        // pointer to the slot holding the `hkbCharacter`, so `character` is passed by address.
        let play: PlayAnimationByBehaviorNameFn = unsafe { core::mem::transmute(address) };
        unsafe { play(&raw mut character, name.as_ptr()) };
        true
    }

    /// The creature's chr id -- `4500` for a Flying Dragon -- from its `NpcParam` row.
    ///
    /// `NpcParam` rows are `<chr><4 digits>`, so the id is the row divided by ten thousand, the
    /// same arithmetic `scripts/er-moveset-table-gen.py` keys the shipped table by. The offset
    /// comes from `offset_of!` because the `eldenring` crate models this field.
    pub(crate) fn npc_param_id(self) -> Option<u32> {
        let at = self.0 + core::mem::offset_of!(CsChrIns, npc_param_id);
        let row = unsafe { safe_read_i32(at) }?;
        u32::try_from(row).ok().map(|row| row / 10_000)
    }

    /// `CSChrBehaviorModule+0x30 rootMotion`, squared magnitude -- telemetry only.
    ///
    /// Read beside `staged` and `published`: staged-but-not-published means `[vt+0x50]` never
    /// ran; published with zero root motion means the vector never became a locomotion clip;
    /// published with root motion and a still position means a clip plays while something holds
    /// the body (one run read `0.0031356404` with the position unchanged to five decimals for 13 s).
    /// `0.056` per frame is walking pace at 60 fps, but idle sway also translates a little, so the
    /// `anim` id printed on the same line tells the two apart.
    pub(crate) fn root_motion_squared(self) -> Option<f32> {
        let behavior = self.module(modules::BEHAVIOR)?;
        let [x, y, z] = read_vec3(behavior + chr_behavior_module::ROOT_MOTION)?;
        Some(z.mul_add(z, x.mul_add(x, y * y)))
    }

    /// `CS::ChrIns::IsDead` -- `chrCtrl->ctrlModifier->ChrCtrlModifierData._1cFlags & 1`.
    pub(crate) fn is_dead_flag(self) -> Option<bool> {
        let ctrl = self.chr_ctrl()?;
        let modifier = unsafe { safe_read_usize(ctrl + chr_ctrl::MODIFIER) }?;
        if !unsafe { is_heap_aligned_ptr(modifier) } {
            return None;
        }
        let at = modifier + chr_ctrl_modifier::DATA + chr_ctrl_modifier::FLAGS_1C;
        unsafe { safe_read_i32(at) }
            .map(|flags| (flags as u32) & chr_ctrl_modifier::FLAG_IS_DEAD != 0)
    }

    /// Dead by either signal. HP is the direct one and is checked first; the flag is the engine's
    /// own predicate and catches a death that has not yet zeroed the counter.
    pub(crate) fn is_dead(self) -> bool {
        if self.hp().is_some_and(|hp| hp <= 0) {
            return true;
        }
        self.is_dead_flag().unwrap_or(false)
    }

    /// Does the whole pointer chain the engine needs still resolve?
    pub(crate) fn is_live(self) -> bool {
        self.chr_ctrl().is_some() && self.position().is_some()
    }

    /// The creature's real `ComManipulator`, read from `ChrCtrl+0x18`, never from the `+0x3b0`
    /// override.
    pub(crate) fn real_manipulator(self) -> Option<usize> {
        let ctrl = self.chr_ctrl()?;
        let manip = unsafe { safe_read_usize(ctrl + chr_ctrl::MANIPULATOR) }?;
        unsafe { is_heap_aligned_ptr(manip) }.then_some(manip)
    }

    /// Point the creature's real `ComManipulator` at our patched vtable.
    ///
    /// Not a second object in the `ChrCtrl+0x3b0` override: fourteen sites resolve
    /// `chrManipulator ?? manipulator` and use the answer as an object, which splits the matched
    /// publish/consume pair across two objects:
    ///
    /// ```text
    /// publish:  FUN_1403cdc20(manip, vec)   writes ChrManipulator +0x10 AND +0x70
    /// consume:  FUN_1403cd770(manip, out)   MOVUPS XMM0,[RCX+0x10] ; MOVAPS [RDX],XMM0 ; RET
    /// caller:   FUN_1403cbff0(ChrCtrl*)     resolves chrManipulator ?? manipulator,
    ///                                       then calls FUN_1403cd770 on the result
    /// ```
    ///
    /// (`FUN_1403cd4c0`, called on the same pointer, reads `+0x20`..`+0x50`.) So `+0x3b0` stays
    /// `NULL`, which also avoids the `ChrCtrl::Unref` `DLPanic`.
    ///
    /// Refuses unless the manipulator is still this creature's and still holds the exact vptr the
    /// copy was taken from.
    pub(crate) fn install_manipulator_vtable(
        self,
        real_com: usize,
        original: usize,
        patched: usize,
    ) -> bool {
        if self.real_manipulator() != Some(real_com) {
            return false;
        }
        // A non-null `ChrCtrl+0x3b0` means another owner (an older build of this mod, or another
        // mod) already drives this creature.
        let Some(ctrl) = self.chr_ctrl() else {
            return false;
        };
        if unsafe { safe_read_usize(ctrl + chr_ctrl::MANIPULATOR_OVERRIDE) } != Some(0) {
            return false;
        }
        if unsafe { safe_read_usize(real_com) } != Some(original) {
            return false;
        }
        // Just proven readable and holding the expected vptr.
        unsafe { (real_com as *mut usize).write(patched) };
        true
    }

    /// Put the creature's original vtable pointer back.
    ///
    /// Our patched table lives in a page we free, so [`crate::possess::teardown`] orders this
    /// before the `Thunk` is dropped. Addressed by the recorded `real_com` rather than through the
    /// `ChrIns`, which can be freed while possessed. Four outcomes, one a failure:
    ///
    /// * the address will not read -- the object is gone, nothing to undo, success;
    /// * it holds our table -- restore it, success;
    /// * it holds the original already -- somebody beat us to it, success;
    /// * it holds anything else -- another owner has it, and stomping that is worse than leaving
    ///   it alone.
    pub(crate) fn restore_manipulator_vtable(
        real_com: usize,
        original: usize,
        patched: usize,
    ) -> bool {
        match unsafe { safe_read_usize(real_com) } {
            None => true,
            Some(current) if current == patched => {
                unsafe { (real_com as *mut usize).write(original) };
                true
            }
            Some(current) => current == original,
        }
    }

    /// Co-locate: ask the engine to move this character to `position` facing `yaw`, on its own
    /// next `updatePos`.
    ///
    /// Fills the request buffer the engine drains every frame for network ghosts:
    /// `ChrCtrl::UpdatePositions` reads `chrProxyFlags`, calls `ForceSetPosition` and
    /// `SetOrientation`, syncs the havok proxies, zeroes the delta matrix and clears the flags.
    /// `ForceSetPosition` snaps `prevUpdatePosition` too (no per-frame fall delta), and the drain
    /// pushes into `WorldChrManImp::GetNetChrSyncPositionUpdateBuffer`, so unmodded clients see it.
    ///
    /// `yaw` is Euler radians in `.y`: the drain feeds `SetOrientation`, which feeds `EulerToQuat`.
    pub(crate) fn request_move(self, position: [f32; 3], yaw: Option<f32>) -> bool {
        let Some(ctrl) = self.chr_ctrl() else {
            return false;
        };
        if !position.iter().all(|v| v.is_finite()) {
            return false;
        }
        let mut flags = chr_ctrl::CHR_PROXY_FLAG_POSITION;
        if !write_vec4(
            ctrl + chr_ctrl::RAGDOLL_POSITION,
            FloatVector4::new(position[0], position[1], position[2], 1.0),
        ) {
            return false;
        }
        if let Some(yaw) = yaw.filter(|v| v.is_finite())
            && write_vec4(
                ctrl + chr_ctrl::RAGDOLL_ROTATION,
                FloatVector4::new(0.0, yaw, 0.0, 0.0),
            )
        {
            flags |= chr_ctrl::CHR_PROXY_FLAG_ROTATION;
        }
        let at = ctrl + chr_ctrl::CHR_PROXY_FLAGS;
        let existing = unsafe { safe_read_i32(at) }.unwrap_or(0) as u32;
        write_u32(at, existing | flags)
    }

    /// `ChrIns+0x6c teamType`, or `None` when the byte does not read.
    pub(crate) fn team_type(self) -> Option<u8> {
        // Safety: `ReadProcessMemory`-backed; an unmapped address answers `None`.
        unsafe { safe_read_u8(self.0 + chr_ins::TEAM_TYPE) }
    }

    /// Put this character on `team`, which decides who its lock-on can see.
    ///
    /// `CS::ChrIns::GetTeamType` has two overrides above this byte: a `SpecialEffect` with state
    /// info `0x84` forces [`chr_ins::TEAM_TYPE_CHARMED`] (agreeing with possession), and a
    /// `ChrSlotSys` `TemporaryTeamType` slot (network state) wins outright.
    pub(crate) fn set_team_type(self, team: u8) -> bool {
        write_u8(self.0 + chr_ins::TEAM_TYPE, team)
    }

    /// `ChrIns+0xd0 lockOnTargetPos` -- where the lock-on system last put this character's lock
    /// point, in physics space.
    ///
    /// `camOverrideChrIns` makes the possessed creature the lock-on subject, so `FUN_140716260`
    /// writes this every frame a lock is held. Nothing clears it on release; see
    /// [`crate::possess::intent::aim`].
    pub(crate) fn lock_on_target_pos(self) -> Option<[f32; 3]> {
        read_vec3(self.0 + chr_ins::LOCK_ON_TARGET_POS)
    }

    /// Invincibility, exactly as `CS::ChrIns::EnableInvincible` writes it.
    pub(crate) fn set_invincible(self, on: bool) -> bool {
        let at = self.0 + chr_ins::CHR_FLAGS_1C5;
        if on {
            set_bits_u8(at, chr_ins::INVINCIBLE, 0)
        } else {
            set_bits_u8(at, 0, chr_ins::INVINCIBLE)
        }
    }

    /// Set the tint alpha and zero its modifier, a per-frame decay (`SetFadeInOut` writes
    /// `-alpha/duration` into it).
    pub(crate) fn set_alpha(self, alpha: f32) -> bool {
        let held = write_f32(self.0 + chr_ins::TINT_ALPHA_MULTIPLIER_MODIFIER, 0.0);
        write_f32(self.0 + chr_ins::TINT_ALPHA_MULTIPLIER, alpha) && held
    }

    /// Silence this character, and optionally stop what it is already playing.
    ///
    /// `stop_playing` is a one-shot the engine consumes in `PostPhysicsSafe`, so it is passed
    /// `true` once at possession start and `false` on every per-frame re-assert.
    pub(crate) fn set_muted(self, muted: bool, stop_playing: bool) -> bool {
        let at = self.0 + chr_ins::CHR_FLAGS_1C8;
        if muted {
            let set = if stop_playing {
                chr_ins::MUTE_SOUND | chr_ins::STOP_PLAYING_SOUNDS
            } else {
                chr_ins::MUTE_SOUND
            };
            set_bits_u8(at, set, 0)
        } else {
            set_bits_u8(at, 0, chr_ins::MUTE_SOUND)
        }
    }

    /// Set or clear the no-attack debug flag, and always clear no-move.
    ///
    /// `offset` comes from `layout::debug_flags_offset`. No-move is always cleared because the body
    /// is driven by [`Self::request_move`].
    pub(crate) fn set_no_attack(self, offset: usize, on: bool) -> bool {
        let at = self.0 + offset;
        let Some(current) = (unsafe { safe_read_i32(at) }) else {
            return false;
        };
        let mut flags = current as u32 & !chr_ins::DEBUG_FLAG_NO_MOVE;
        if on {
            flags |= chr_ins::DEBUG_FLAG_NO_ATTACK;
        } else {
            flags &= !chr_ins::DEBUG_FLAG_NO_ATTACK;
        }
        write_u32(at, flags)
    }

    /// The creature's `AiIns`, proven by an identity round trip to be the live AI object of this
    /// body; the layout canary for every `AiIns` write.
    ///
    /// `ComManipulator` embeds its `CSComThinkOwner` at `+0xc8`, so `AiIns+0x0` must equal
    /// `manipulator + 0xc8` exactly; `CSComThinkOwner+0x10` must be our `ChrCtrl` and
    /// `ChrManipulator+0xa8` our `ChrIns`:
    ///
    /// ```text
    /// ChrIns --+0x58--> ChrCtrl --+0x18--> ComManipulator --+0xc0--> AiIns
    ///    ^                  ^                     |  ^                  |
    ///    +------------------|---------------------+  |    +0x0 (comThinkOwner)
    ///     ChrManipulator+0xa8|                       |                  |
    ///                        +-- CSComThinkOwner+0x10 +--- == manip+0xc8 <-+
    /// ```
    ///
    /// The manipulator is the real one from `ChrCtrl+0x18`, which `ChrIns::GetAiInsFromManipulator`
    /// and `EnemyIns::GetChrManipulator` also use. A build that moved any offset cannot close the
    /// loop by accident; a stray write inside the `0xf0d0`-byte `AiIns` would fault on nothing.
    ///
    /// The `walkType` range check is the one soft conjunct: `CSAiFunc::MoveTo` writes `2 - walk`
    /// and `ClearMoveRequest` writes `0`, so a live field holds `0..=2`.
    fn validated_ai_ins(self) -> Option<usize> {
        let ctrl = self.chr_ctrl()?;
        let manip = self.real_manipulator()?;
        // Leg one: the manipulator we reached from this ChrIns names it back.
        if unsafe { safe_read_usize(manip + manipulator::OWNING_CHR) }? != self.0 {
            return None;
        }
        let ai = unsafe { safe_read_usize(manip + manipulator::AI_INS) }?;
        if !unsafe { is_heap_aligned_ptr(ai) } {
            return None;
        }
        // Leg two: the AI object's owner is the manipulator's own inline member, exactly.
        let owner = unsafe { safe_read_usize(ai + ai_ins::COM_THINK_OWNER) }?;
        if owner != manip + manipulator::COM_THINK_OWNER {
            return None;
        }
        // Leg three: the member's own back-pointer names the manipulator it is embedded in...
        if unsafe { safe_read_usize(owner + com_think_owner::COM_MANIP_OWNER) }? != manip {
            return None;
        }
        // ...and leg four, it points back at this body.
        if unsafe { safe_read_usize(owner + com_think_owner::CHR_CTRL) }? != ctrl {
            return None;
        }
        let walk = unsafe { safe_read_i32(ai + ai_ins::WALK_TYPE) }?;
        if !(ai_ins::WALK_TYPE_STOP..=ai_ins::WALK_TYPE_RUN).contains(&walk) {
            return None;
        }
        Some(ai)
    }

    /// The address of `pathData->target`, or `None` when the chain does not check out.
    pub(crate) fn ai_path_target(self) -> Option<usize> {
        let path_data = unsafe { safe_read_usize(self.validated_ai_ins()? + ai_ins::PATH_DATA) }?;
        if !unsafe { is_heap_aligned_ptr(path_data) } {
            return None;
        }
        let target = path_data + ai_path_data::TARGET;
        read_vec3(target).map(|_| target)
    }

    /// Read `AiIns.walkType` back, for telemetry only. `None` means the AI object did not validate
    /// this frame.
    pub(crate) fn read_walk_type(self) -> Option<i32> {
        let ai = self.validated_ai_ins()?;
        unsafe { safe_read_i32(ai + ai_ins::WALK_TYPE) }
    }

    /// Read `AiIns.wantToMoveTo` back, for telemetry only. See [`Self::read_walk_type`].
    pub(crate) fn read_want_to_move_to(self) -> Option<[f32; 3]> {
        let ai = self.validated_ai_ins()?;
        read_vec3(ai + ai_ins::WANT_TO_MOVE_TO)
    }

    /// Write this frame's movement intent -- all four fields `CSAiFunc::MoveTo` writes.
    ///
    /// `wantToMoveTo` and `pathData->target` both get [`IntentWrite::aim`] (the walk target until
    /// [`IntentWrite::aiming_at`] is called), because neither wins in every branch of
    /// `AiIns::UpdateMovement`; the body faces it. The walk direction itself is staged by the driver
    /// at `ComManipulator+0x140`. Gated on [`Self::validated_ai_ins`]; returns whether the stores
    /// happened, not whether they survived (see [`Self::read_move_intent`]).
    pub(crate) fn write_move_intent(self, write: IntentWrite) -> bool {
        let Some(ai) = self.validated_ai_ins() else {
            return false;
        };
        let value = FloatVector4::new(write.aim[0], write.aim[1], write.aim[2], 1.0);
        // Optional: `CS::AiIns::ClearMoveRequest` calls `FUN_1402e7640(pathData)` ->
        // `AiPathData::ClearFollowPathParams`, and this crate never rebuilds a path
        // (`FUN_1402c65e0`), so the other three must not depend on it.
        let path = self
            .ai_path_target()
            .is_some_and(|target_at| write_vec4(target_at, value));
        let want = write_vec4(ai + ai_ins::WANT_TO_MOVE_TO, value);
        // None short-circuited: each field is written every frame.
        let walk = write_i32(ai + ai_ins::WALK_TYPE, write.walk_type);
        let turn = write_i32(ai + ai_ins::TURN_TARGET, write.turn_target);
        let _ = path;
        want && walk && turn
    }

    /// What `walkType` and `wantToMoveTo.x` hold right now -- telemetry, not part of
    /// [`Self::write_move_intent`]'s verdict: on about half of frames the goal machine has already
    /// run `AiIns::ClearMoveRequest` (`walkType = 0`, `wantToMoveTo` at the body's position).
    pub(crate) fn read_move_intent(self) -> Option<(i32, f32)> {
        let ai = self.validated_ai_ins()?;
        let walk = unsafe { safe_read_i32(ai + ai_ins::WALK_TYPE) }?;
        let target_x = unsafe { safe_read_f32(ai + ai_ins::WANT_TO_MOVE_TO) }?;
        Some((walk, target_x))
    }

    /// What sits in the staging slot the engine publishes from, all four components; proof that
    /// `[vt+0x50]` is computing a move vector.
    pub(crate) fn staged_move_vector(self) -> Option<[f32; 4]> {
        read_vec4(self.real_manipulator()? + manipulator::PENDING_MOVE_VECTOR)
    }

    /// What the engine has published at `ChrManipulator+0x10`, all four components.
    ///
    /// The consume side is `FUN_1403cd770` -- `MOVUPS XMM0,[RCX+0x10]; MOVAPS [RDX],XMM0; RET` --
    /// called by `FUN_1403cbff0` on `chrManipulator ?? manipulator`, which with the vtable swizzle
    /// is the object `FUN_1403cdc20` publishes into. For `w`, see [`read_vec4`].
    pub(crate) fn published_move_vector(self) -> Option<[f32; 4]> {
        read_vec4(self.real_manipulator()? + manipulator::PUBLISHED_MOVE_VECTOR)
    }

    /// `ChrCtrl.chrProxyFlags`, logged as a control.
    ///
    /// `CS::ChrCtrl::ShouldUpdateAi` returns false when it is non-zero, and `[vt+0x50]` returns on
    /// it before publishing. Measured `0` on a possessed creature.
    pub(crate) fn chr_proxy_flags(self) -> Option<u32> {
        let at = self.chr_ctrl()? + chr_ctrl::CHR_PROXY_FLAGS;
        unsafe { safe_read_i32(at) }.map(|flags| flags as u32)
    }

    /// Stop the creature, the way `CS::AiIns::ClearMoveRequest` stops one.
    ///
    /// Called on release: goal selection's next `Activate` writes `walkType` itself, but a frame
    /// or more later, and until then the creature would keep our last run order.
    pub(crate) fn stop_move_intent(self) -> bool {
        let Some(at) = self.position() else {
            return false;
        };
        self.write_move_intent(IntentWrite::stopped(at))
    }

    /// The physics capsule's horizontal half-extent, in metres -- `CSChrPhysicsModule+0x344`.
    ///
    /// The field that decides overlap; the offset is the camera layer's. Populated by
    /// `CSChrPhysicsModule::InitForEnemy` from `NpcParam.hitRadius`, so the spawn layer places the
    /// creature after readiness.
    pub(crate) fn hit_radius(self) -> Option<f32> {
        let at = self.physics()? + crate::camera::layout::chr_physics_module::HIT_RADIUS;
        unsafe { safe_read_f32(at) }.filter(|v| v.is_finite())
    }

    /// The capsule height, `CSChrPhysicsModule+0x340` -- what `ChrIns::GetPhysicsHitHeight`
    /// returns.
    ///
    /// Named in [`crate::camera::layout`] with the radius. [`crate::possess::body_size`] reads it
    /// on both characters for the ratio.
    pub(crate) fn hit_height(self) -> Option<f32> {
        let at = self.physics()? + crate::camera::layout::chr_physics_module::HIT_HEIGHT;
        unsafe { safe_read_f32(at) }.filter(|v| v.is_finite())
    }

    /// The render scale on this character's `ChrCtrl`, `{X, Y, Z}`.
    ///
    /// Read at possession start so release restores what was there (another mod may have scaled
    /// it from the constructor's `1.0`).
    pub(crate) fn body_scale(self) -> Option<[f32; 3]> {
        read_vec3(self.chr_ctrl()? + chr_ctrl::SCALE_SIZE)
    }

    /// Set the render scale, writing both copies the way `ChrCtrl::SetScaleSize` does.
    ///
    /// The function's whole body is two three-float stores, into `ChrCtrl` and into the
    /// `CSChrDataModule` at `owner->modules[0]` (byte proof on
    /// [`super::layout::chr_ctrl::SCALE_SIZE`]). Render transform only; collision and hurtbox do not
    /// move -- see [`crate::possess::body_size`].
    pub(crate) fn set_body_scale(self, scale: [f32; 3]) -> bool {
        if !scale.iter().all(|v| v.is_finite() && *v > 0.0) {
            return false;
        }
        let Some(ctrl) = self.chr_ctrl() else {
            return false;
        };
        let Some(data) = self.module(modules::DATA) else {
            return false;
        };
        let mut wrote = true;
        for (index, value) in scale.iter().enumerate() {
            let step = index * size_of::<f32>();
            wrote &= write_f32(ctrl + chr_ctrl::SCALE_SIZE + step, *value);
            wrote &= write_f32(data + chr_data_module::SCALE_SIZE + step, *value);
        }
        wrote
    }

    /// Tell the engine this character was last standing here, a fall-death safety write.
    ///
    /// `CSChrFallModule`'s landing handler charges a fall of
    /// `lastGroundedPosition.y - GetPosition().y` -- byte-proven, unique in both images, at 1.16.2
    /// `0x14044dd1f` and 1.17 `0x14044e27f`:
    ///
    /// ```text
    /// 48 8b 88 90 01 00 00   MOV RCX,[RAX+0x190]     ; ChrIns->modules
    /// 48 8b 59 68            MOV RBX,[RCX+0x68]      ; ->physics
    /// e8 ?? ?? ?? ??         CALL GetPosition
    /// 0f 10 b3 50 01 00 00   MOVUPS XMM6,[RBX+0x150] ; lastGroundedPosition
    /// 0f c6 f6 55            SHUFPS XMM6,XMM6,0x55   ; .y
    /// f3 0f 5c 70 04         SUBSS  XMM6,[RAX+0x4]   ; - position.y
    /// ```
    ///
    /// Above `DAT_14329e658` (`0.30 m`) `CSChrFallModule::Update` dispatches the landing
    /// notification through manipulator vtable slot `+0x80`, and above the damage thresholds it
    /// charges `hpMax * ratio` through `CSChrDataModule::ChangeHP` with `deathType = Fall`. The
    /// damage is gated by `FUN_14044e730` on `IsImmuneToAttack` (`CALL [R9+0x1d8]` at
    /// `0x14044e866`), so [`chr_ins::INVINCIBLE`] covers a running possession; this write covers
    /// the frames either side, when the bit is off. [`Self::request_move`] leaves this field alone.
    ///
    /// `Y` is clamped by [`fall::grounded_pin`] to the lower of the target and the body's own
    /// height: the body keeps its full-size proxy while carried (`ChrCtrl::updatePos` runs
    /// `CSChrPhysicsModule::doUpdates` right after draining our teleport), so it can sit below the
    /// placed point.
    pub(crate) fn pin_last_grounded(self, position: [f32; 3]) -> bool {
        let Some(physics) = self.physics() else {
            return false;
        };
        if !position.iter().all(|v| v.is_finite()) {
            return false;
        }
        let body_y = unsafe { safe_read_f32(physics + chr_physics_module::POSITION + 4) };
        let pinned = fall::grounded_pin(position, body_y);
        write_vec4(
            physics + chr_physics_module::LAST_GROUNDED_POSITION,
            FloatVector4::new(pinned[0], pinned[1], pinned[2], 1.0),
        )
    }

    /// Everything the fall path reads off this character, in one pointer walk; co-location
    /// telemetry only. An unresolved physics module reports every field as `None`.
    pub(crate) fn fall_state(self) -> FallState {
        let Some(physics) = self.physics() else {
            return FallState::default();
        };
        let flag = |offset: usize| unsafe { safe_read_u8(physics + offset) }.map(|byte| byte != 0);
        FallState {
            position: read_vec3(physics + chr_physics_module::POSITION),
            last_grounded: read_vec3(physics + chr_physics_module::LAST_GROUNDED_POSITION),
            on_ground: flag(chr_physics_module::STANDING_ON_SOLID_GROUND),
            falling: flag(chr_physics_module::FALLING),
            touching_ground: flag(chr_physics_module::IS_TOUCHING_GROUND),
            max_step_height: unsafe {
                safe_read_f32(physics + chr_physics_module::MAX_STEP_HEIGHT)
            },
            capsule_half_height: unsafe {
                safe_read_f32(physics + chr_physics_module::CAPSULE_HALF_HEIGHT)
            },
        }
    }
}

/// The real local player, as a `ChrIns` address.
///
/// `PlayerIns.chr_ins` is the struct's first field, so the `PlayerIns` pointer is the `ChrIns`
/// pointer -- the same identity `RespawnPlayer` relies on.
pub(crate) fn main_player() -> Option<Chr> {
    let world_chr_man = unsafe { WorldChrMan::instance() }.ok()?;
    let player = world_chr_man.main_player.as_ref()?;
    Some(Chr::new(core::ptr::from_ref(&player.chr_ins) as usize))
}

/// Point the camera and lock-on at `chr`, or hand them back with `None`.
///
/// This writes `WorldChrManDbg+0xb8 camOverrideChrIns`, which only
/// `WorldChrManImp::GetMainPlayerIns` and four siblings read. `PlayerIns::IsMainPlayerIns`
/// compares against the raw `WorldChrManImp+0x1e508` and ignores the override, so the ~670
/// identity, damage and save consumers keep pointing at the real player while the ~40 camera and
/// lock-on consumers follow the creature. Repointing `mainPlayerIns` instead is a hard blocker (`PlayerIns` is `0x740` and `EnemyIns` is
/// `0x5e0`, and `PlayerIns.playerGameData@+0x580` aliases `EnemyIns.manipulator@+0x580`, so null
/// guards never fire).
///
/// Nothing has to be cleaned up on despawn either: `WorldChrManImp::RemoveChrIns` nulls this field
/// when the character being removed is the one it names.
pub(crate) fn set_camera_override(chr: Option<Chr>) -> bool {
    let Ok(dbg) = (unsafe { WorldChrManDbg::instance() }) else {
        return false;
    };
    let at = core::ptr::from_ref(dbg) as usize + world_chr_man_dbg::CAM_OVERRIDE_CHR_INS;
    if unsafe { safe_read_usize(at) }.is_none() {
        return false;
    }
    unsafe { (at as *mut usize).write(chr.map_or(0, Chr::address)) };
    true
}

/// Is the camera currently pointed at `chr`?
pub(crate) fn camera_override_is(chr: Chr) -> bool {
    let Ok(dbg) = (unsafe { WorldChrManDbg::instance() }) else {
        return false;
    };
    let at = core::ptr::from_ref(dbg) as usize + world_chr_man_dbg::CAM_OVERRIDE_CHR_INS;
    let current = unsafe { safe_read_usize(at) };
    current == Some(chr.address())
}

/// Metres from the possessed creature to the nearest other live enemy.
///
/// What the moveset dispatcher bands on. Not a lock-on distance: `CSLockTgtMan` is not modelled
/// and has no offset verified on 1.17. The player's co-located body is `ChrType::Player`, so it is
/// excluded.
///
/// `None` means nothing is within the fifty-unit search radius, which the dispatcher reads as
/// [`crate::moveset::dispatch::Band::Far`]. Called only on a frame with a press, because it walks
/// every loaded `ChrSet`.
pub(crate) fn nearest_hostile_distance(creature: Chr) -> Option<f32> {
    let settings = TargetSettings {
        mode: TargetMode::Nearest,
        ..TargetSettings::default()
    };
    // `pick_target` excludes the character it is given.
    let (target, _) = pick_target(settings, creature);
    let (from, to) = (creature.position()?, target?.position()?);
    let squared = (to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2) + (to[2] - from[2]).powi(2);
    squared.is_finite().then(|| squared.sqrt())
}

/// Why a target could not be found, by mode, for the refusal message.
pub(crate) fn describe_no_target(mode: TargetMode, candidates: usize) -> String {
    match mode {
        TargetMode::LockOn => {
            format!("nothing locked on ({candidates} enemies loaded) -- lock on and press again")
        }
        TargetMode::Nearest | TargetMode::Crosshair => {
            format!("no enemy within reach ({candidates} loaded)")
        }
        TargetMode::ChrId => format!("no loaded enemy matches chr_id ({candidates} loaded)"),
        // Unreachable while the engine diverts spawn mode into `begin_spawn` before any search.
        TargetMode::Spawn => {
            "spawn mode creates a character rather than searching for one, so this refusal means \
             the spawn path was not taken"
                .to_owned()
        }
    }
}

/// How far a `nearest`/`crosshair` search will reach, in physics-space units squared.
///
/// Fifty units: past melee range and short of the next encounter.
const MAX_TARGET_DISTANCE_SQUARED: f32 = 50.0 * 50.0;

/// Find the character `settings` selects, and count what was considered.
///
/// Returns `(target, candidates_seen)`.
pub(crate) fn pick_target(settings: TargetSettings, player: Chr) -> (Option<Chr>, usize) {
    let Ok(world_chr_man) = (unsafe { WorldChrMan::instance() }) else {
        return (None, 0);
    };
    let locked_on = world_chr_man
        .main_player
        .as_ref()
        .map(|player| player.locked_on_enemy);

    // The four ChrSets that hold no enemies, by address; the same walk `er-enemynpc-effects` uses.
    let excluded = [
        core::ptr::from_ref(&world_chr_man.player_chr_set) as usize,
        core::ptr::from_ref(&world_chr_man.ghost_chr_set) as usize,
        core::ptr::from_ref(&world_chr_man.summon_buddy_chr_set) as usize,
        core::ptr::from_ref(&world_chr_man.debug_chr_set) as usize,
    ];
    let mut chr_sets: Vec<usize> = Vec::with_capacity(16);
    chr_sets.push(core::ptr::from_ref(&world_chr_man.open_field_chr_set.base) as usize);
    for chr_set in world_chr_man.chr_sets.iter().flatten() {
        let address = chr_set.as_ptr() as usize;
        if excluded.contains(&address) || chr_sets.contains(&address) {
            continue;
        }
        chr_sets.push(address);
    }

    let player_position = player.position();
    let mut candidates = 0usize;
    let mut best: Option<(f32, Chr)> = None;
    for address in chr_sets {
        let chr_set = unsafe { &*(address as *const ChrSet<CsChrIns>) };
        for chr_ins in chr_set.characters() {
            let at = core::ptr::from_ref(chr_ins) as usize;
            if at == player.address() || chr_ins.chr_type != ChrType::Npc {
                continue;
            }
            // `special_effect` is null on a character still being constructed, and reading
            // through it crashes; read it as a raw pointer and skip.
            let special_effect =
                unsafe { *(core::ptr::from_ref(&chr_ins.special_effect).cast::<usize>()) };
            if special_effect == 0 {
                continue;
            }
            let chr = Chr::new(at);
            if chr.is_dead() || !chr.is_live() {
                continue;
            }
            candidates += 1;

            match settings.mode {
                TargetMode::ChrId => {
                    if chr_ins.npc_param_id == settings.chr_id || chr_ins.npc_id == settings.chr_id
                    {
                        return (Some(chr), candidates);
                    }
                }
                TargetMode::LockOn => {
                    if locked_on.is_some_and(|handle| {
                        !handle.is_empty() && handle == chr_ins.field_ins_handle
                    }) {
                        return (Some(chr), candidates);
                    }
                }
                // Crosshair behaves as nearest until the camera's forward vector is reversed.
                TargetMode::Nearest | TargetMode::Crosshair => {
                    let (Some(from), Some(to)) = (player_position, chr.position()) else {
                        continue;
                    };
                    let distance = (to[0] - from[0]).powi(2)
                        + (to[1] - from[1]).powi(2)
                        + (to[2] - from[2]).powi(2);
                    if distance <= MAX_TARGET_DISTANCE_SQUARED
                        && best.is_none_or(|(best_distance, _)| distance < best_distance)
                    {
                        best = Some((distance, chr));
                    }
                }
                // Intercepted by the engine before this walk.
                TargetMode::Spawn => {}
            }
        }
    }
    (best.map(|(_, chr)| chr), candidates)
}

/// Read the left thumbstick as a movement request. `None` when no pad is connected, or when the
/// stick is inside the deadzone.
pub(crate) fn read_move_stick(movement: &crate::settings::MovementSettings) -> Option<Stick> {
    // A deflected pad wins over the keys; no pad and a resting stick both fall through.
    if let Some(stick) = crate::input::read_left_stick().and_then(|(x, y)| Stick::from_xinput(x, y))
    {
        return Some(stick);
    }
    let (x, y) = crate::input::read_move_keys(
        movement.forward,
        movement.back,
        movement.left,
        movement.right,
    )?;
    Stick::from_axes(x, y)
}

/// Everyone else in the session, reduced to what the net-damage ledger needs.
///
/// Walks `WorldChrMan.player_chr_set`, the population `FUN_14044a1b0` sorts into categories 1
/// and 2; the main player is identified by pointer against `WorldChrMan.main_player`. Sampled on
/// a cadence, see [`crate::possess::netdamage::Ledger::due`].
pub(crate) fn players_in_world() -> Vec<netdamage::Seen> {
    let Ok(world_chr_man) = (unsafe { WorldChrMan::instance() }) else {
        return Vec::new();
    };
    let main_player = world_chr_man
        .main_player
        .as_ref()
        .map(|player| core::ptr::from_ref(&player.chr_ins) as usize);
    let mut seen = Vec::new();
    for player in world_chr_man.player_chr_set.characters() {
        let at = core::ptr::from_ref(&player.chr_ins) as usize;
        // Same half-built-character guard as `pick_target`.
        let special_effect =
            unsafe { *(core::ptr::from_ref(&player.chr_ins.special_effect).cast::<usize>()) };
        if special_effect == 0 {
            continue;
        }
        let chr = Chr::new(at);
        seen.push(netdamage::Seen {
            address: at,
            is_main_player: main_player == Some(at),
            chr_type: player.chr_ins.chr_type as i32,
            team: chr.team_type(),
            hp: chr.hp(),
        });
    }
    seen
}

/// The last player-versus-player damage packet this process received.
///
/// Read-only, from one 2.7.2.0 data RVA refused on any other build; see
/// [`crate::possess::layout::packet15_receive`]. `None` means the build is unmeasured or the read
/// faulted, which the ledger reports as such rather than as no packets.
pub(crate) fn last_received_damage_packet() -> Option<netdamage::ReceivedPacket> {
    let base = game_rva_named(packet15_receive::BUFFER_RVA, "PACKET15_RECEIVE_BUFFER_RVA").ok()?;
    // Each handle is two `u32`s read as one `usize`, so a partial read is a miss.
    let dealer = unsafe { safe_read_usize(base + packet15_receive::DEALER_HANDLE) }? as u64;
    let victim = unsafe { safe_read_usize(base + packet15_receive::VICTIM_HANDLE) }? as u64;
    let damage = unsafe { safe_read_u16(base + packet15_receive::DAMAGE) }? as i16;
    let stamina = unsafe { safe_read_u16(base + packet15_receive::STAMINA) }? as i16;
    Some(netdamage::ReceivedPacket {
        dealer,
        victim,
        damage,
        stamina,
    })
}
