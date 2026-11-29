//! The vtable swizzle: the creature's own `ComManipulator` pointed at a copy of its vtable with
//! `UpdateAi` no-oped, so its brain stops and nothing else changes.
//!
//! `[vt+0x48]` is `if (aiIns && ShouldUpdateAi) AiIns::Update(aiIns, dt)` (goal selection, target
//! acquisition, path replanning, AI timers); `[vt+0x50]` runs `AiIns::UpdateMovement` and publishes
//! the move vector. Damage, animation and physics hang off `ChrIns::Update`, untouched. Every other
//! slot is copied verbatim.
//!
//! Not a separate object in the `ChrCtrl+0x3b0` override: fourteen sites resolve
//! `chrManipulator ?? manipulator` and use the answer as an object (enumerate with
//! `find-deobf-field-access.py 0x3b0`), splitting the publish/consume pair (see
//! `game::Chr::install_manipulator_vtable`); measured 2026-09-02 as `staged == published` on the
//! real object with the body frozen to five decimals. `+0x3b0` stays `NULL`.
//!
//! 55 slots, `0x1B8` bytes, agreed by three oracles: an `.rdata` COL-boundary scan putting all
//! eight manipulator vtables at `0x1b8`, Ghidra's curated `ChrManipulator_vtable` (55 fields / 440
//! bytes), and both game images. MSVC's `CompleteObjectLocator` at `vptr[-1]` (read by
//! `dynamic_cast` and `GetRuntimeClassMetadata`) is copied first, and the handed-out address is one
//! slot past it.
//!
//! The original vptr must go back before the page is freed or the creature destroyed;
//! `Step::RestoreManipulatorVtable` in `crate::possess::teardown` is the critical step.

// The emitter is pure byte arithmetic, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

/// Slots in a `ChrManipulator` vtable. See the module docs for the three oracles.
pub(crate) const SLOT_COUNT: usize = 55;

/// Bytes in that vtable, as the oracles measured; a test asserts `SLOT_COUNT * 8` agrees.
pub(crate) const VTABLE_BYTES: usize = 0x1b8;

/// `[vt+0x08]` -- the scalar deleting destructor, copied verbatim: the engine owns the object's
/// lifetime.
pub(crate) const SLOT_DESTRUCTOR: usize = 0x08;

/// `[vt+0x48]` -- `UpdateAi`, the one slot replaced.
pub(crate) const SLOT_UPDATE_AI: usize = 0x48;

/// A no-op destructor would leak the manipulator and leave our freed page in its vptr.
const _: () = assert!(SLOT_DESTRUCTOR != SLOT_UPDATE_AI);

/// Bytes reserved for the no-op stub, padded so a fall-through lands on a breakpoint.
pub(crate) const STUB_STRIDE: usize = 16;

/// The MSVC RTTI `CompleteObjectLocator` pointer at `vptr[-1]`, copied with the table.
pub(crate) const RTTI_SLOT_BYTES: usize = core::mem::size_of::<usize>();

/// `int3`. Pads the stub out to [`STUB_STRIDE`].
const INT3: u8 = 0xcc;

/// The no-op that replaces `UpdateAi`: `xor eax, eax; ret`, the body `ComManipulator`'s own
/// `[vt+0xf8]` already has. `this` already is the real `ComManipulator`.
#[must_use]
pub(crate) fn no_op_stub_bytes() -> [u8; STUB_STRIDE] {
    let mut out = [INT3; STUB_STRIDE];
    // 31 c0  xor eax, eax
    // c3     ret
    out[..3].copy_from_slice(&[0x31, 0xc0, 0xc3]);
    out
}

/// The patched vtable: the creature's own, with [`SLOT_UPDATE_AI`] pointed at the no-op.
#[must_use]
pub(crate) fn patched_vtable(original: &[usize], no_op_at: usize) -> Vec<usize> {
    let mut out = original.to_vec();
    if let Some(slot) = out.get_mut(SLOT_UPDATE_AI / core::mem::size_of::<usize>()) {
        *slot = no_op_at;
    }
    out
}

/// Where each piece sits inside the single page.
pub(crate) mod plan {
    use super::{RTTI_SLOT_BYTES, STUB_STRIDE, VTABLE_BYTES};

    /// The copied `vptr[-1]` RTTI pointer, first, so the vtable that follows is what we hand out.
    pub(crate) const RTTI_AT: usize = 0;
    /// The vtable proper. This address is what goes in the object's vptr.
    pub(crate) const VTABLE_AT: usize = RTTI_AT + RTTI_SLOT_BYTES;
    /// The single no-op stub.
    pub(crate) const STUB_AT: usize = VTABLE_AT + VTABLE_BYTES;
    /// Total bytes to reserve.
    pub(crate) const TOTAL_BYTES: usize = STUB_AT + STUB_STRIDE;

    const _: () = assert!(VTABLE_AT.is_multiple_of(8));
    /// One `VirtualAlloc` page.
    const _: () = assert!(TOTAL_BYTES <= 0x1000);
}

#[cfg(windows)]
pub(crate) use windows_impl::Thunk;

#[cfg(windows)]
mod windows_impl {
    use super::{RTTI_SLOT_BYTES, SLOT_COUNT, no_op_stub_bytes, patched_vtable, plan};
    use er_game_base::mem::{is_heap_aligned_ptr, safe_read_usize};

    unsafe extern "system" {
        fn VirtualAlloc(
            address: *mut core::ffi::c_void,
            size: usize,
            allocation_type: u32,
            protect: u32,
        ) -> *mut core::ffi::c_void;
        fn VirtualFree(address: *mut core::ffi::c_void, size: usize, free_type: u32) -> i32;
    }

    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_RELEASE: u32 = 0x8000;
    const PAGE_EXECUTE_READWRITE: u32 = 0x40;

    /// A patched vtable for one creature's real `ComManipulator`, plus the original vptr to put
    /// back. The restore must run before `Drop` (which frees the page); [`crate::possess::teardown`]
    /// enforces it.
    #[derive(Debug)]
    pub(crate) struct Thunk {
        page: *mut u8,
        real_com: usize,
        original_vptr: usize,
    }

    // The page is reached only from the game task thread; `PossessionEngine` requires `Send`.
    unsafe impl Send for Thunk {}

    impl Thunk {
        /// Copy `real_com`'s vtable and patch `UpdateAi` out of the copy; installs nothing.
        /// `None` when the vtable will not read or the page cannot be reserved.
        pub(crate) fn build(real_com: usize) -> Option<Self> {
            let original_vptr = unsafe { safe_read_usize(real_com) }?;
            if !unsafe { is_heap_aligned_ptr(original_vptr) } {
                return None;
            }
            // Every read checked: a table that is not fully mapped is declined.
            let rtti = unsafe { safe_read_usize(original_vptr.checked_sub(RTTI_SLOT_BYTES)?) }?;
            let mut slots = Vec::with_capacity(SLOT_COUNT);
            for index in 0..SLOT_COUNT {
                slots.push(unsafe { safe_read_usize(original_vptr + index * 8) }?);
            }

            let page = unsafe {
                VirtualAlloc(
                    core::ptr::null_mut(),
                    plan::TOTAL_BYTES,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                )
            }
            .cast::<u8>();
            if page.is_null() {
                return None;
            }
            unsafe { core::ptr::write_bytes(page, 0, plan::TOTAL_BYTES) };

            let stub = no_op_stub_bytes();
            unsafe {
                core::ptr::copy_nonoverlapping(stub.as_ptr(), page.add(plan::STUB_AT), stub.len());
            }
            let table = patched_vtable(&slots, page as usize + plan::STUB_AT);
            unsafe {
                page.add(plan::RTTI_AT).cast::<usize>().write(rtti);
                core::ptr::copy_nonoverlapping(
                    table.as_ptr(),
                    page.add(plan::VTABLE_AT).cast::<usize>(),
                    SLOT_COUNT,
                );
            }
            Some(Self {
                page,
                real_com,
                original_vptr,
            })
        }

        /// The vtable pointer this thunk hands the creature's manipulator.
        pub(crate) fn vtable_address(&self) -> usize {
            self.page as usize + plan::VTABLE_AT
        }

        /// The real `ComManipulator` whose vtable this patches.
        pub(crate) fn real_com(&self) -> usize {
            self.real_com
        }

        /// The vptr that was there before, and the value the restore puts back.
        pub(crate) fn original_vptr(&self) -> usize {
            self.original_vptr
        }
    }

    impl Drop for Thunk {
        fn drop(&mut self) {
            // No recovery is possible from a Drop.
            unsafe { VirtualFree(self.page.cast(), 0, MEM_RELEASE) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for a creature's real vtable: 55 distinct, recognisable pointers.
    fn original_table() -> Vec<usize> {
        (0..SLOT_COUNT)
            .map(|index| 0x1_4000_0000 + index * 0x10)
            .collect()
    }

    /// The engine reads past a shorter table.
    #[test]
    fn the_vtable_is_fifty_five_slots_and_exactly_0x1b8_bytes() {
        assert_eq!(SLOT_COUNT, 55);
        assert_eq!(VTABLE_BYTES, 0x1b8);
        assert_eq!(SLOT_COUNT * core::mem::size_of::<usize>(), VTABLE_BYTES);
    }

    /// Exactly one slot differs, and it is `UpdateAi`.
    #[test]
    fn the_patched_table_changes_update_ai_and_nothing_else() {
        let original = original_table();
        let patched = patched_vtable(&original, 0xdead_0000);
        assert_eq!(patched.len(), SLOT_COUNT);
        let update_ai = SLOT_UPDATE_AI / core::mem::size_of::<usize>();
        for index in 0..SLOT_COUNT {
            if index == update_ai {
                assert_eq!(patched[index], 0xdead_0000, "the no-op");
            } else {
                assert_eq!(
                    patched[index], original[index],
                    "slot {index} must be verbatim"
                );
            }
        }
    }

    #[test]
    fn the_destructor_slot_is_copied_verbatim_and_is_not_the_no_op() {
        let original = original_table();
        let patched = patched_vtable(&original, 0xdead_0000);
        let destructor = SLOT_DESTRUCTOR / core::mem::size_of::<usize>();
        assert_eq!(patched[destructor], original[destructor]);
        assert_ne!(patched[destructor], 0xdead_0000);
        assert_ne!(SLOT_DESTRUCTOR, SLOT_UPDATE_AI);
    }

    /// The no-op returns false and touches nothing.
    #[test]
    fn the_update_ai_stub_is_xor_eax_ret_and_padded_to_a_breakpoint() {
        let stub = no_op_stub_bytes();
        assert_eq!(&stub[..3], &[0x31, 0xc0, 0xc3]);
        assert!(stub[3..].iter().all(|&byte| byte == INT3));
        assert_eq!(stub.len(), STUB_STRIDE);
        // No jump of any kind.
        assert!(!stub.windows(2).any(|pair| pair == [0xff, 0xa0]));
    }

    /// The RTTI pointer is inside the allocation, one pointer before the vtable.
    #[test]
    fn the_rtti_slot_sits_one_pointer_before_the_vtable() {
        assert_eq!(plan::VTABLE_AT - plan::RTTI_AT, RTTI_SLOT_BYTES);
        assert_eq!(RTTI_SLOT_BYTES, core::mem::size_of::<usize>());
        assert_eq!(plan::STUB_AT, plan::VTABLE_AT + VTABLE_BYTES);
        assert_eq!(plan::TOTAL_BYTES, plan::STUB_AT + STUB_STRIDE);
    }

    /// A short table is not padded, and the patch does not land off its end.
    #[test]
    fn a_short_original_table_is_copied_as_far_as_it_goes_and_no_further() {
        let short: Vec<usize> = vec![0x1234; 4];
        let patched = patched_vtable(&short, 0xdead_0000);
        assert_eq!(patched.len(), 4, "no invented slots");
        assert!(
            patched.iter().all(|&slot| slot == 0x1234),
            "and no patch off the end"
        );
    }
}
