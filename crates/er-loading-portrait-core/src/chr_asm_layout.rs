//! `CS::ChrAsm` member offsets the loading-portrait pipeline reads out of live game memory.
//!
//! Offsets come from the typed `fromsoftware-rs` layout, so upstream drift fails the build, and
//! each also carries a `const _: () = assert!(.. == 0xNN)` against the game's own instructions:
//! the binding is a hand-written 1.16.2 model whose `unkNN` names are unreliable
//! (`FD4StepTemplateBase::unk48` is at 0x50).
//!
//! The measurement the pins freeze: `CS::ChrAsm::ChrAsm` (1.16.2 0x1403be1b0; 1.17 and 2.7.2.0
//! 0x1403be1c0, 161 bytes) aligns 38/38 instructions across the two de-Arxan'd images with six field offsets
//! -- 0x0, 0x4, 0x24, 0x7c, 0xd4, 0xdc -- every one held and none moved. Reproduce with
//! `scripts/pair-object-field-drift.py --pair 0x1403be1b0:161 0x1403be1c0:161 --base rcx
//! --base rsi`; the same rows are frozen in `scripts/check-object-field-offsets.py`.

use eldenring::cs::ChrAsm;

pub const CHR_ASM_SIZE: usize = core::mem::size_of::<ChrAsm>();
/// Runtime `ChrAsm` member offsets, for assembling a runtime-layout image from the SERIALIZED save
/// sections (which store the same blocks in a different order; see
/// `SerializedSaveSlot::runtime_chr_asm_image`).
pub const CHR_ASM_EQUIPMENT_OFFSET: usize = core::mem::offset_of!(ChrAsm, equipment);
pub const CHR_ASM_GAITEM_HANDLES_OFFSET: usize = core::mem::offset_of!(ChrAsm, gaitem_handles);
pub const CHR_ASM_EQUIPMENT_PARAM_IDS_OFFSET: usize =
    core::mem::offset_of!(ChrAsm, equipment_param_ids);
// The three above are what the binding says; these are what the game does. `CS::ChrAsm::ChrAsm`
// (0x1403be1c0) constructs the object front to back and every one of them is a store or a
// callee's `this`, not an inference:
//
//   0x00  `movl $-1,(%rcx)`                                       unk0
//   0x04  `mov %ebx,0x4(%rcx)`   (ebx = 0)                        unk4
//   0x08  `add $0x8,%rcx ; call 0x1404c55a0`   -> `CS::ChrAsmEquipment::ChrAsmEquipment`
//   0x24  `lea 0x24(%rsi),%rcx` with edx=4, r8d=0x16              array ctor, 22 x 4 bytes
//   0xd4  `movq $-1,0xd4(%rsi)`                                   eight bytes: unkd4 and unkd8
//   0x7c  `lea 0x7c(%rsi),%rdi ; mov $0x16,%ecx ; rep stos %eax`  22 dwords of -1
//   0xdc  `lea 0xdc(%rsi),%rax` + a 12-iteration byte loop        boltLoadedStates, ends at 0xe8
//
// The named callee at 0x8 identifies `equipment`, and the two independent `0x16`s make
// ENTRY_COUNT 22. Ghidra's 1.16.2 type agrees (`equipment` 0x8, `equipmentGaItemHandles` 0x24,
// `equipmentParamIds` 0x7c, object size 0xe8).
/// Bytes in `CS::ChrAsmEquipment`, the block at `ChrAsm+0x08` that carries `armStyle` and the
/// per-hand selected-slot indices. Derived from the two neighbouring offsets rather than assumed:
/// the ctor walk above shows `equipment` starting at 0x08 and the gaitem-handle array ctor taking
/// `ChrAsm+0x24`, so the block is exactly the 0x1c bytes between them -- which is also the seven
/// dwords the serialized record carries (`[armStyle, ...]`, measured `[3, 0, 0, 1, 1, 1, 1]`).
pub const CHR_ASM_EQUIPMENT_SIZE: usize = CHR_ASM_GAITEM_HANDLES_OFFSET - CHR_ASM_EQUIPMENT_OFFSET;
const _: () = assert!(CHR_ASM_EQUIPMENT_SIZE == 0x1c);
const _: () = assert!(CHR_ASM_EQUIPMENT_OFFSET == 0x08);
const _: () = assert!(CHR_ASM_GAITEM_HANDLES_OFFSET == 0x24);
const _: () = assert!(CHR_ASM_EQUIPMENT_PARAM_IDS_OFFSET == 0x7c);
/// Index of `ProtectorHead` within `ChrAsm::gaitem_handles` / `ChrAsm::equipment_param_ids`; the four
/// armor slots are head/chest/hands/legs at `+0..+3`. Grounded in the disassembly, not assumed:
/// `CS::ChrAsm::EquipProtectorOrAccessory` (0x1403bf4a0) is literally `add $0xc,%edx; jmp
/// EquipItem`, and `CS::ChrAsm::GetProtectorParamIdBySlot` (0x1403be960) is `lea 0xc(%rdx),%eax
/// ; movslq %eax,%rdx ; mov 0x7c(%rcx,%rdx,4),%eax ; ret`.
pub const CHR_ASM_PROTECTOR_HEAD_INDEX: usize = 12;
/// Number of protector (armor) slots the portrait resolution oracle covers: head, chest, hands, legs.
pub const CHR_ASM_PROTECTOR_SLOT_COUNT: usize =
    crate::portrait_equip::PORTRAIT_EQUIP_PROTECTOR_SLOT_COUNT;
/// Entries in `ChrAsm::gaitem_handles` and in `ChrAsm::equipment_param_ids`. The ctor pins it: after
/// `lea 0x7c(%rsi),%rdi` it runs `mov $0x16,%ecx ; rep stos %eax,(%rdi)` with `eax = -1`
/// (0x1403be223..0x1403be232), i.e. 0x16 = 22 dwords.
pub const CHR_ASM_EQUIPMENT_ENTRY_COUNT: usize = 22;
/// `ChrAsm::unk0` (+0x00). Together with `unkd4`/`unkd8` this is a whole-outfit override input, not
/// padding: see `CHR_ASM_OVERRIDE_ABSENT`. Its typed field is private in `fromsoftware-rs`, so the
/// offset is spelled out here rather than taken from `offset_of!`; the ctor writes it first
/// (`movl $0xffffffff,(%rcx)` at 0x1403be1e0), which is what pins it to +0.
pub const CHR_ASM_UNK0_OFFSET: usize = 0x00;
/// `ChrAsm::unkd4` (+0xd4) -- the head whole-outfit override.
///
/// A layout walk (one array past the last public field), since the member is private upstream; the
/// number itself comes from the ctor: `movq $-1,0xd4(%rsi)` at 0x1403be218, an eight-byte store
/// setting both `unkd4` and `unkd8`. 0xdc (`boltLoadedStates`) brackets the pair from above.
pub const CHR_ASM_UNKD4_OFFSET: usize = CHR_ASM_EQUIPMENT_PARAM_IDS_OFFSET
    + CHR_ASM_EQUIPMENT_ENTRY_COUNT * core::mem::size_of::<i32>();
/// `ChrAsm::unkd8` (+0xd8) -- the CHEST/HANDS/LEGS whole-outfit override.
pub const CHR_ASM_UNKD8_OFFSET: usize = CHR_ASM_UNKD4_OFFSET + core::mem::size_of::<i32>();
const _: () = assert!(CHR_ASM_UNKD4_OFFSET == 0xd4);
const _: () = assert!(CHR_ASM_UNKD8_OFFSET == 0xd8);
/// The value `unk0`/`unkd4`/`unkd8` must hold for the renderer to dress a character from its per-slot
/// `equipment_param_ids`. These three fields are read with signed tests by the model-resource request
/// `FUN_1409e86f0` (0x1409e8c94..0x1409e8cf7, every branch a `js`), and a non-negative value in
/// any of them forces the whole outfit from arithmetic on that value instead:
///
/// ```text
///   head  (category 1): unkd4 >= 0 -> unkd4
///   chest (category 2): unkd8 >= 0 -> unkd8 + 100
///   hands (category 3): unkd8 >= 0 -> unkd8 + 200 ; else unk0 >= 0 -> unk0 + 200
///   legs  (category 4): unkd8 >= 0 -> unkd8 + 300
/// ```
///
/// A zeroed image renders param ids 0/100/200/300, rows that do not exist, so nothing resolves: a
/// fully nude portrait. `CS::ChrAsm::ChrAsm` (0x1403be1c0) sets all three to -1, and a hand-built
/// image must match.
pub const CHR_ASM_OVERRIDE_ABSENT: i32 = crate::portrait_equip::PORTRAIT_EQUIP_OVERRIDE_ABSENT;
/// `CSMenuProfModelRend` -> its live stage-0 `ChrAsm`, the one the model build actually reads.
///
/// Do not substitute +0x548. The renderer holds three `ChrAsm` stages: +0x548 is the inbox that
/// `set_model_source` writes, +0x33c is the staged copy, and +0x130 is live. `STEP_Init_Setup`
/// (0x140bbb880) snapshots the inbox into +0x33c exactly once and never dereferences it again, while
/// `STEP_Wait_Play` (0x140bbbc60) re-runs the model-resource request `FUN_1409e86f0` against +0x130
/// every frame a model instance exists. +0x548 reports what we handed the renderer, not what it
/// renders.
pub const PROFILE_RENDERER_CHR_ASM_LIVE_OFFSET: usize = 0x130;

/// `CSMenuProfModelRend` -> the inbox `ChrAsm`, the one `set_model_source` writes and mutilates.
///
/// `FUN_140bbb3e0`, the ChrAsm getter `FUN_140bbfda0` passes around, is the whole function
/// `return param_1 + 0x548;`, and `FUN_140bbb430(renderer, source)` is
/// `ChrAsm::Copy(renderer + 0x548, source)`. The feed's eight weapon clears and two
/// default-protector writes land here, so the record's param ids are restored here before the kick.
pub const PROFILE_RENDERER_CHR_ASM_INBOX_OFFSET: usize = 0x548;

/// `CS::CSChrAsmModelIns::chrAsmArmStyle` (+0x328) -- the two-hand state on the model instance, the
/// object that owns weapon placement.
///
/// From the 1.16.2 dump's type: `CSChrAsmModelIns` is 880 bytes with `chrAsmArmStyle:
/// ChrAsmArmStyle` at +0x328, `dummyPolyLocationModifiers: CSFD4LocationChrAsmMdlDmypolyProxy*[27]`
/// at +0x100 and `partsArray: CSPartsModelIns*[25]` at +0x1d8. The portrait's instance is built by
/// `FUN_140bbcf90` (`HeapAlloc(0x370)` = 880) and stored at `renderer+0x778`.
///
/// The native path never writes it, so a two-handed portrait holds its off-hand out to the side.
/// The setters the constructor's caller invokes (`0x1409ecec0`, `0x1409ecd80`, `0x1409ed150`)
/// touch flag bits at +0x20 and a pointer at +0x320; none sets arm style.
pub const CHR_ASM_MODEL_INS_ARM_STYLE_OFFSET: usize = 0x328;

/// `CS::CSChrAsmModelIns` -> the first of its part-model node pointers.
///
/// The model submit `0x1409eb100` draws every non-null slot of `model_ins+0x28 .. +0x100`, one
/// pointer per attached piece of armor, weapon and body part.
///
/// The pointers are allocations, so comparing the array across a rebuild tells a rebuild with new
/// gear, a rebuild with the same gear, and no rebuild at all apart.
pub const CHR_ASM_MODEL_INS_PARTS_NODE_OFFSET: usize = 0x28;
/// Slots in that array, i.e. `(0x100 - 0x28) / 8`.
pub const CHR_ASM_MODEL_INS_PARTS_NODE_COUNT: usize = 27;
const _: () = assert!(
    CHR_ASM_MODEL_INS_PARTS_NODE_OFFSET
        + CHR_ASM_MODEL_INS_PARTS_NODE_COUNT * core::mem::size_of::<usize>()
        == 0x100
);
