//! The one fault-safe address-space walk the read-side oracles share: `VirtualQuery` over the
//! 47-bit user space, and a bulk `ReadProcessMemory` of each committed, readable region in 64 KiB
//! chunks, handing every pointer-aligned qword to the caller's match.
//!
//! Used by `title_binding::scan_for_owner` (the title owner) and `dialog_active::scan_for_dialog`
//! (a displayed dialog). Each caller keeps its own needles and its own zero-needle refusal: this
//! walk compares nothing, so a needle of 0 is the caller's to refuse before it calls in.
//!
//! The chunk read keeps partial reads: `er_game_base::mem::read_bytes` requires the whole buffer
//! (`read == out.len()`), while a chunk here that reads short is trimmed to its last whole word
//! and still scanned.

use core::ffi::c_void;

/// One `ReadProcessMemory` per 64 KiB keeps the address-space walk fast.
const SCAN_CHUNK: usize = 0x10000;
/// Upper scan bound (top of the 47-bit user address space).
const SCAN_MAX: usize = 1usize << 47;

const CURRENT_PROCESS: isize = -1;
const MEM_COMMIT: u32 = 0x1000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_GUARD: u32 = 0x100;

/// Windows `MEMORY_BASIC_INFORMATION` (x64). Only `base_address`, `region_size`,
/// `state`, `protect` are read; declared with the documented layout so `repr(C)`
/// pads `region_size` to +0x18 exactly like the OS struct.
#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryBasicInformation {
    base_address: usize,
    allocation_base: usize,
    allocation_protect: u32,
    partition_id: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    mem_type: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualQuery(addr: *const c_void, buf: *mut MemoryBasicInformation, len: usize) -> usize;
    fn ReadProcessMemory(
        process: isize,
        base_address: *const c_void,
        buffer: *mut c_void,
        size: usize,
        bytes_read: *mut usize,
    ) -> i32;
}

/// Bulk-read `len` bytes at `addr` into `buf` and hand each whole, aligned qword to `matches`
/// as `(address, value)`; the first `Some` it returns ends the chunk. A failed read scans
/// nothing, and a short read is trimmed to its last whole word. Fault-safe: the bulk read
/// never faults.
fn scan_chunk<T>(
    addr: usize,
    len: usize,
    buf: &mut [u8],
    matches: &mut impl FnMut(usize, usize) -> Option<T>,
) -> Option<T> {
    let mut read: usize = 0;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS,
            addr as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            len,
            &mut read,
        )
    };
    if ok == 0 {
        return None;
    }
    let word = core::mem::size_of::<usize>();
    let usable = read.min(len) & !(word - 1);
    let mut i = 0usize;
    while i + word <= usable {
        let val = usize::from_ne_bytes(buf[i..i + word].try_into().ok()?);
        if let Some(hit) = matches(addr + i, val) {
            return Some(hit);
        }
        i += word;
    }
    None
}

/// Bounded, fault-safe full address-space walk. Every committed region without
/// `PAGE_NOACCESS`/`PAGE_GUARD` whose size is at least `min_region` (the caller's object must
/// fit in it) is read chunk by chunk, and each qword is offered to `matches` as
/// `(address, value)`; the first `Some` ends the walk.
pub(super) fn scan_readable<T>(
    min_region: usize,
    mut matches: impl FnMut(usize, usize) -> Option<T>,
) -> Option<T> {
    let mut buf = vec![0u8; SCAN_CHUNK];
    let mut address: usize = 0;
    while address < SCAN_MAX {
        let mut info: MemoryBasicInformation = unsafe { core::mem::zeroed() };
        let queried = unsafe {
            VirtualQuery(
                address as *const c_void,
                &mut info,
                core::mem::size_of::<MemoryBasicInformation>(),
            )
        };
        if queried == 0 {
            break;
        }
        let region_base = info.base_address;
        let size = info.region_size;
        let next = region_base.saturating_add(size);
        let readable = info.state == MEM_COMMIT && info.protect & (PAGE_NOACCESS | PAGE_GUARD) == 0;
        if readable && size >= min_region {
            let mut region_off = 0usize;
            while region_off < size {
                let chunk = (size - region_off).min(SCAN_CHUNK);
                let chunk_base = region_base + region_off;
                if let Some(hit) = scan_chunk(chunk_base, chunk, &mut buf, &mut matches) {
                    return Some(hit);
                }
                region_off = region_off.saturating_add(chunk);
            }
        }
        if next <= address {
            break;
        }
        address = next;
    }
    None
}
