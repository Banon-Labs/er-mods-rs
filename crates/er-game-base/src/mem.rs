//! Tier A: fault-safe RAM readers + game module base / RVA resolution.
//!
//! Implemented over raw `#[link(name = "kernel32")]` externs so this stays a zero-dependency leaf
//! every DLL and er-telemetry-core can sit on.

use core::ffi::c_void;

/// `-1` cast to a handle: the current-process pseudo-handle accepted by
/// `ReadProcessMemory` without an `OpenProcess` round-trip.
const CURRENT_PROCESS_PSEUDO_HANDLE: isize = -1;
/// `ReadProcessMemory` returns a Win32 `BOOL`; zero means failure.
const RPM_FALSE: i32 = 0;
/// Init sentinel for the out-params / accumulators (was
/// `TITLE_OWNER_SCAN_START_ADDRESS` in the product tree; it is simply 0).
const ZERO: usize = 0;

unsafe extern "system" {
    fn GetModuleHandleA(module_name: *const u8) -> isize;
    fn ReadProcessMemory(
        process: isize,
        base_address: *const c_void,
        buffer: *mut c_void,
        size: usize,
        bytes_read: *mut usize,
    ) -> i32;
    fn WriteProcessMemory(
        process: isize,
        base_address: *mut c_void,
        buffer: *const c_void,
        size: usize,
        bytes_written: *mut usize,
    ) -> i32;
}

/// Resolve the running game module's base address (`GetModuleHandleA(NULL)`).
pub fn game_module_base() -> Result<usize, String> {
    let module = unsafe { GetModuleHandleA(core::ptr::null()) };
    if module == 0 {
        return Err("failed to resolve game module: GetModuleHandleA(NULL) returned 0".to_string());
    }
    Ok(module as usize)
}

/// `game_module_base() + rva`, if the running build is the one `rva` was measured on.
///
/// Every rva in this workspace is a 2.7.2.0 rva. On 2.7.2.0 this is plain addition; on any other
/// build it is an `Err`, so a caller that ignores the error cannot call into whatever now occupies
/// those bytes. See [`crate::game_build::resolve_game_address`].
///
/// `#[track_caller]` puts the caller's `file:line` into the refusal line: this unnamed spelling
/// has ~150 call sites (one session logged 339,764 refusals of `0x140000000`, RVA 0, from
/// `delay_delete_pending` with nothing naming the site).
#[track_caller]
pub fn game_rva(rva: u32) -> Result<usize, String> {
    resolve_rva(rva, "game_rva", core::panic::Location::caller())
}

/// `game_module_base() + rva`, for an address about to be handed to a hook API.
///
/// `er_hook::MhHook::new`, `register_union_hook` and `register_shared_hook` run the address
/// through [`crate::game_build::resolve_detour_address`] themselves (build and detour allowlist),
/// so this does no check of its own: the `Result` is the module-base lookup only.
pub fn game_rva_for_hook(rva: u32) -> Result<usize, String> {
    Ok(game_module_base()? + rva as usize)
}

/// [`game_rva`], but the caller names the address so a refusal is attributable by name as well
/// as by source line. Prefer this form when a name exists.
#[track_caller]
pub fn game_rva_named(rva: u32, what: &'static str) -> Result<usize, String> {
    resolve_rva(rva, what, core::panic::Location::caller())
}

/// Shared body of [`game_rva`] and [`game_rva_named`]: resolve `rva` for the running build,
/// labelling any refusal with both the name and the source line that asked for it.
///
/// `at` is passed in: in this untracked helper `#[track_caller]` would report `game_rva` itself.
fn resolve_rva(rva: u32, what: &str, at: &core::panic::Location<'_>) -> Result<usize, String> {
    let raw = game_module_base()? + rva as usize;
    crate::game_build::resolve_game_address_fmt(
        raw,
        format_args!("{what} @ {}:{}", at.file(), at.line()),
    )
    .ok_or_else(|| {
        format!(
            "rva 0x{rva:x} was measured on {} and the running build is another: {}",
            crate::game_build::SUPPORTED_FILE_VERSION,
            crate::game_build::describe_build()
        )
    })
}

/// `base + rva` for a read on the supported build -- or `0` on any other.
///
/// Zero, because the callers are fault-tolerant reads of game globals
/// (`safe_read_usize(crate::mem::game_data_addr(base, FOO_RVA, "FOO_RVA"))`) that already handle a
/// null global, so a refusal takes that path unchanged.
///
/// A stale read does not announce itself: every `.data` global moved when 1.17 shipped (most by
/// +0x4070) and `safe_read_usize` returned whatever occupied the old slot (measured: a garbage
/// repository pointer reached `CreateTpfResCap`, which divided by zero 894ms into boot).
///
/// Never use this for a call target. Zero is a safe address to fail a read at and a fatal one to
/// jump to; call sites must take the `Option` from [`crate::game_build::resolve_game_address`]
/// and decide what refusing means for them.
pub fn game_data_addr(base: usize, rva: usize, what: &'static str) -> usize {
    crate::game_build::resolve_game_address(base + rva, what).unwrap_or(0)
}

/// [`game_data_addr`] for an indexed global -- a table row, an array element -- returning
/// `base + rva + byte_offset`, or `0` when the base RVA has no mapping.
///
/// `game_data_addr(base, TABLE_RVA, "TABLE") + slot * 8` turns a refusal into a non-zero address
/// past an `if address != 0` guard; a write through it faults (the loading-portrait teardown
/// nulls `table[slot]`). Adding the offset here keeps the refusal `0`.
pub fn game_data_addr_offset(
    base: usize,
    rva: usize,
    what: &'static str,
    byte_offset: usize,
) -> usize {
    match game_data_addr(base, rva, what) {
        ZERO => ZERO,
        address => address + byte_offset,
    }
}

/// Read a pointer-sized game global by RVA: resolve the address for the running build, then read
/// it fault-tolerantly. `0` for a refusal, an unmapped address, or a genuinely null global.
///
/// One call because the halves are unsafe apart: resolving without a safe read faults on a
/// refusal's `0`, and safe-reading without resolving returns whatever occupies the slot on another
/// patch. Safe: the address is resolved here and the read is kernel-validated.
pub fn read_global_ptr(base: usize, rva: usize, what: &'static str) -> usize {
    unsafe { safe_read_usize(game_data_addr(base, rva, what)) }.unwrap_or(ZERO)
}

/// [`read_global_ptr`] for a byte-sized global. `0` for a refusal or an unreadable address.
pub fn read_global_u8(base: usize, rva: usize, what: &'static str) -> u8 {
    unsafe { safe_read_u8(game_data_addr(base, rva, what)) }.unwrap_or(ZERO as u8)
}

/// Store a byte into a game global by RVA. Returns whether the store happened.
///
/// An unresolved store corrupts whatever lives at a moved global (2026-08-29: the title's
/// zero-input menu-accept byte moved +0x4080 on 1.17 and a raw store hit a neighbouring byte).
///
/// # Safety
///
/// `rva` must name a byte-sized game global. The store itself is guarded: nothing is written when
/// the address cannot be resolved for the running build.
pub unsafe fn write_global_u8(base: usize, rva: usize, what: &'static str, value: u8) -> bool {
    let at = game_data_addr(base, rva, what);
    if at == ZERO {
        return false;
    }
    unsafe { *(at as *mut u8) = value };
    true
}

/// Cheap heap-pointer sanity check: above the low 64 KiB reserve and 8-byte aligned.
///
/// # Safety
///
/// No precondition: integer arithmetic only. The `unsafe` marker is kept for signature
/// compatibility across every DLL. `true` is a plausibility screen, not proof `ptr` is mapped.
pub unsafe fn is_heap_aligned_ptr(ptr: usize) -> bool {
    const HEAP_LO: usize = 0x10000;
    const PTR_ALIGN_MASK: usize = 0x7;
    ptr >= HEAP_LO && (ptr & PTR_ALIGN_MASK) == ZERO
}

/// True if `vtable` falls inside the game image span `[base+0x1000, base+0x3000000)`.
pub fn vtable_in_game_image(vtable: usize, base: usize) -> bool {
    const MODULE_MIN_OFFSET: usize = 0x1000;
    const MODULE_SPAN_FALLBACK: usize = 0x3000000;
    vtable >= base + MODULE_MIN_OFFSET && vtable < base + MODULE_SPAN_FALLBACK
}

/// Fault-tolerant pointer-sized read: returns `None` on unmapped/freed memory
/// instead of raising an access violation.
///
/// # Safety
///
/// `addr` has no precondition: any value, including 0, a freed pointer, or a wholly
/// unmapped address, is safe to pass. The read goes through `ReadProcessMemory`, which
/// validates the range in the kernel and returns `FALSE` rather than raising an access
/// violation, so this function cannot fault on a bad address -- that fault-tolerance is
/// the entire reason it exists.
///
/// What the caller owns is the meaning of the bytes that come back. A successful read
/// only proves those bytes were mapped at that instant; it does not prove they are a
/// live object of the expected type, and the game may free or overwrite the region on
/// another thread immediately afterwards. Treat the value as a sample, not a borrow.
///
/// The `unsafe` marker is about interpretation, not memory validity, and is kept for signature
/// compatibility across every DLL. The other `safe_read_*` functions share this contract.
pub unsafe fn safe_read_usize(addr: usize) -> Option<usize> {
    let mut value: usize = ZERO;
    let mut read: usize = ZERO;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *const c_void,
            &mut value as *mut usize as *mut c_void,
            core::mem::size_of::<usize>(),
            &mut read,
        )
    };
    if ok != RPM_FALSE && read == core::mem::size_of::<usize>() {
        Some(value)
    } else {
        None
    }
}

/// Fault-tolerant i32 read (None on unmapped memory).
///
/// # Safety
///
/// As [`safe_read_usize`]: no precondition on `addr`; the caller owns the bytes' meaning.
pub unsafe fn safe_read_i32(addr: usize) -> Option<i32> {
    let mut value: i32 = 0;
    let mut read: usize = ZERO;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *const c_void,
            &mut value as *mut i32 as *mut c_void,
            core::mem::size_of::<i32>(),
            &mut read,
        )
    };
    if ok != RPM_FALSE && read == core::mem::size_of::<i32>() {
        Some(value)
    } else {
        None
    }
}

/// Fault-tolerant i32 store: answers whether the four bytes were written.
///
/// The write twin of [`safe_read_i32`]: `WriteProcessMemory` validates the range in the kernel and
/// answers `FALSE` where a raw store through a wrong offset chain would fault in a game thread.
///
/// # Safety
///
/// `addr` has no precondition -- 0, a freed pointer or wholly unmapped memory are all safe to
/// pass, and answer `false`. What the caller owns is that the four bytes at `addr` are a field the
/// engine will tolerate being changed: this cannot tell a sort key from a vtable pointer.
pub unsafe fn safe_write_i32(addr: usize, value: i32) -> bool {
    let mut written: usize = ZERO;
    let ok = unsafe {
        WriteProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *mut c_void,
            &value as *const i32 as *const c_void,
            core::mem::size_of::<i32>(),
            &mut written,
        )
    };
    ok != RPM_FALSE && written == core::mem::size_of::<i32>()
}

/// Fault-tolerant f32 read (None on unmapped memory).
///
/// # Safety
///
/// As [`safe_read_usize`]: no precondition on `addr`; the caller owns the bytes' meaning.
pub unsafe fn safe_read_f32(addr: usize) -> Option<f32> {
    let mut value: f32 = 0.0;
    let mut read: usize = ZERO;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *const c_void,
            &mut value as *mut f32 as *mut c_void,
            core::mem::size_of::<f32>(),
            &mut read,
        )
    };
    if ok != RPM_FALSE && read == core::mem::size_of::<f32>() {
        Some(value)
    } else {
        None
    }
}

/// Fault-tolerant single-byte read (None on unmapped memory).
///
/// # Safety
///
/// As [`safe_read_usize`]: no precondition on `addr`; the caller owns the bytes' meaning.
pub unsafe fn safe_read_u8(addr: usize) -> Option<u8> {
    let mut value: u8 = 0;
    let mut read: usize = ZERO;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *const c_void,
            &mut value as *mut u8 as *mut c_void,
            core::mem::size_of::<u8>(),
            &mut read,
        )
    };
    if ok != RPM_FALSE && read == core::mem::size_of::<u8>() {
        Some(value)
    } else {
        None
    }
}

/// Fault-tolerant bulk read into `out`. Returns true only if the whole slice was
/// read (None-equivalent for byte buffers). Used by the `.text` AOB scanner so a
/// drifted/unmapped region fails closed instead of faulting.
///
/// # Safety
///
/// `addr` has no precondition -- see [`safe_read_usize`]. On `false`, `out`'s contents are
/// unspecified but initialised.
pub unsafe fn read_bytes(addr: usize, out: &mut [u8]) -> bool {
    if out.is_empty() {
        return true;
    }
    let mut read: usize = ZERO;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *const c_void,
            out.as_mut_ptr() as *mut c_void,
            out.len(),
            &mut read,
        )
    };
    ok != RPM_FALSE && read == out.len()
}

/// Resolve the running game image's `.text` section as `(start_va, len)` by parsing
/// the in-memory PE headers. Returns `None` if the headers are unreadable or no
/// `.text` section is found. This is the bound for a fault-safe AOB scan; it makes
/// signature-based function discovery version-agnostic (no hardcoded RVAs).
pub fn module_text_range() -> Option<(usize, usize)> {
    crate::pe::text_section(game_module_base().ok()?)
}

/// Fault-tolerant u16 read (None on unmapped memory).
///
/// # Safety
///
/// As [`safe_read_usize`]: no precondition on `addr`; the caller owns the bytes' meaning.
pub unsafe fn safe_read_u16(addr: usize) -> Option<u16> {
    let mut value: u16 = 0;
    let mut read: usize = ZERO;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *const c_void,
            &mut value as *mut u16 as *mut c_void,
            core::mem::size_of::<u16>(),
            &mut read,
        )
    };
    if ok != RPM_FALSE && read == core::mem::size_of::<u16>() {
        Some(value)
    } else {
        None
    }
}

/// Fault-tolerant u32 read (None on unmapped memory).
///
/// # Safety
///
/// As [`safe_read_usize`]: no precondition on `addr`; the caller owns the bytes' meaning.
pub unsafe fn safe_read_u32(addr: usize) -> Option<u32> {
    let mut value: u32 = 0;
    let mut read: usize = ZERO;
    let ok = unsafe {
        ReadProcessMemory(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            addr as *const c_void,
            &mut value as *mut u32 as *mut c_void,
            core::mem::size_of::<u32>(),
            &mut read,
        )
    };
    if ok != RPM_FALSE && read == core::mem::size_of::<u32>() {
        Some(value)
    } else {
        None
    }
}

/// Page granularity for [`safe_read_cstr`]'s walk. Mapping is per-page, so a page is either
/// readable in full or not at all -- which is what makes a page-bounded chunk the largest read
/// that cannot fail merely because of where the string happens to sit.
const PAGE_SIZE: usize = 0x1000;

/// Fault-safe, length-bounded read of a NUL-terminated C string.
///
/// For pointers from outside our code, where `CStr::from_ptr`'s `strlen` faults on non-null
/// garbage (2026-08-23 crashes: `0x011000010e05acda`, `0x0110000107be5e2c`).
///
/// Returns the bytes before the NUL, or `None` if the string is unreadable, if `addr` is null,
/// or if no NUL appears within `max_len` (a failure, not a truncation).
///
/// # Safety
///
/// `addr` has no precondition -- see [`safe_read_usize`]. Every read goes through
/// `ReadProcessMemory`, which fails closed on an unmapped page instead of faulting. The reads
/// are page-bounded so a legitimate string ending in the last mapped page of a region is not
/// rejected just because the next page is absent.
///
/// The caller still owns the meaning of the bytes: a successful read proves only that they were
/// mapped at that instant.
pub unsafe fn safe_read_cstr(addr: usize, max_len: usize) -> Option<Vec<u8>> {
    cstr_walk(addr, max_len, &mut |at, out| unsafe { read_bytes(at, out) })
}

/// The page-bounded walk behind [`safe_read_cstr`], with the actual read injected.
///
/// Split out so the host tests reach it (`ReadProcessMemory` does not exist there). `read` stands
/// in for the kernel: `false` for a range that is not fully readable, as [`read_bytes`].
fn cstr_walk(
    addr: usize,
    max_len: usize,
    read: &mut dyn FnMut(usize, &mut [u8]) -> bool,
) -> Option<Vec<u8>> {
    if addr == ZERO || max_len == ZERO {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    let mut cursor = addr;
    while out.len() < max_len {
        // Never let one read span a page boundary. `ReadProcessMemory` is all-or-nothing, so a
        // read that ran on into an unmapped neighbouring page would report failure for a string
        // that is entirely present in the page it started in.
        let to_page_end = PAGE_SIZE - (cursor & (PAGE_SIZE - 1));
        let want = to_page_end.min(max_len - out.len());
        let mut chunk = vec![0u8; want];
        if !read(cursor, &mut chunk) {
            return None;
        }
        if let Some(nul) = chunk.iter().position(|&byte| byte == 0) {
            out.extend_from_slice(&chunk[..nul]);
            return Some(out);
        }
        out.extend_from_slice(&chunk);
        cursor = cursor.checked_add(want)?;
    }
    None
}

/// The module an address belongs to and its offset within it, or `None` for heap and other
/// non-image memory.
///
/// Where a pointer lives separates a real object from data that reads like one (2026-09-08: a
/// session scan accepted `eldenring.exe+0x3c0cdc0`, the game's own `.data`, and Seamless locked a
/// `std::mutex` that was static data until the stall watchdog fired).
///
/// A `VirtualQuery` that does not land reports `Some(("unqueryable", 0))`, to be refused like an
/// address inside an image. Raw `kernel32` extern: tier A is zero-dependency.
#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct MemoryBasicInformation {
    base_address: usize,
    allocation_base: usize,
    allocation_protect: u32,
    partition_id: u16,
    _pad: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
    _tail: u32,
}

#[cfg(windows)]
unsafe extern "system" {
    fn VirtualQuery(
        address: *const core::ffi::c_void,
        buffer: *mut MemoryBasicInformation,
        length: usize,
    ) -> usize;
}

/// `MEM_IMAGE`: the region is backed by a mapped executable image.
#[cfg(windows)]
const MEM_IMAGE: u32 = 0x0100_0000;

/// See the documentation above the `MemoryBasicInformation` declaration.
#[cfg(windows)]
#[must_use]
pub fn module_backing(candidate: usize) -> Option<(String, usize)> {
    let mut info = MemoryBasicInformation::default();
    // SAFETY: `info` is a live out-param for the duration of the call and the length passed is its
    // own size. `candidate` is only read as a numeric address, never dereferenced.
    let wrote = unsafe {
        VirtualQuery(
            candidate as *const core::ffi::c_void,
            &raw mut info,
            core::mem::size_of::<MemoryBasicInformation>(),
        )
    };
    if wrote == 0 {
        return Some(("unqueryable".to_owned(), 0));
    }
    if info.kind != MEM_IMAGE {
        return None;
    }
    let base = info.allocation_base;
    let name = crate::build_id::module_file_name(base)
        .and_then(|path| {
            path.rsplit(['\\', '/'])
                .next()
                .map(std::borrow::ToOwned::to_owned)
        })
        .unwrap_or_else(|| format!("module@{base:#x}"));
    Some((name, candidate.saturating_sub(base)))
}

/// Host stub: no loaded modules to be inside.
#[cfg(not(windows))]
#[must_use]
pub fn module_backing(_candidate: usize) -> Option<(String, usize)> {
    None
}

/// Loader pointers below this are never a valid PEB, loader block, list node or name buffer: user
/// mode memory below 64 KiB is never mapped, on Windows or under Wine.
#[cfg(all(windows, target_arch = "x86_64"))]
const MODULE_WALK_MIN_PTR: usize = 0x10000;
/// `PEB::Ldr`.
#[cfg(all(windows, target_arch = "x86_64"))]
const PEB_LDR_OFFSET: usize = 0x18;
/// `PEB_LDR_DATA::InMemoryOrderModuleList`.
#[cfg(all(windows, target_arch = "x86_64"))]
const PEB_LDR_IN_MEMORY_ORDER_LIST_OFFSET: usize = 0x20;
/// A list node points at `LDR_DATA_TABLE_ENTRY + 0x10`; subtract to reach the entry.
#[cfg(all(windows, target_arch = "x86_64"))]
const LDR_ENTRY_IN_MEMORY_ORDER_LINKS_OFFSET: usize = 0x10;
#[cfg(all(windows, target_arch = "x86_64"))]
const LDR_ENTRY_DLL_BASE_OFFSET: usize = 0x30;
#[cfg(all(windows, target_arch = "x86_64"))]
const LDR_ENTRY_SIZE_OF_IMAGE_OFFSET: usize = 0x40;
/// `BaseDllName` `UNICODE_STRING`: `Length` (u16, bytes) at +0x58, `Buffer` at +0x60.
#[cfg(all(windows, target_arch = "x86_64"))]
const LDR_ENTRY_BASE_DLL_NAME_OFFSET: usize = 0x58;
#[cfg(all(windows, target_arch = "x86_64"))]
const UNICODE_STRING_BUFFER_OFFSET: usize = 0x8;
/// Most modules walked, so a corrupt or looping loader list cannot spin a fault handler.
#[cfg(all(windows, target_arch = "x86_64"))]
const MODULE_WALK_MAX: usize = 512;
/// Most UTF-16 units read for one module name.
#[cfg(all(windows, target_arch = "x86_64"))]
const MODULE_NAME_MAX_WCHARS: usize = 260;

/// The current thread's PEB pointer, `gs:[0x60]` (`TEB::ProcessEnvironmentBlock` on x86-64). Read
/// directly so the module walk needs no ntdll or psapi call at fault time.
#[cfg(all(windows, target_arch = "x86_64"))]
#[inline(always)]
fn current_peb() -> usize {
    let peb: usize;
    // SAFETY: a segment-relative load of an always-mapped TEB field; touches no stack and no flags.
    unsafe {
        core::arch::asm!(
            "mov {peb}, gs:[0x60]",
            peb = out(reg) peb,
            options(nostack, preserves_flags),
        );
    }
    peb
}

/// The loaded modules as `(base, size, name)`, walked from `PEB->Ldr->InMemoryOrderModuleList`.
///
/// Every read is fault-safe, so a torn or unmapped loader node ends the walk instead of faulting
/// again inside a vectored handler. Empty when the loader chain cannot be read. Modules load over
/// the process lifetime, so take a fresh snapshot per use.
#[cfg(all(windows, target_arch = "x86_64"))]
#[must_use]
pub fn loaded_modules() -> Vec<(usize, usize, String)> {
    let mut modules = Vec::new();
    let peb = current_peb();
    if peb < MODULE_WALK_MIN_PTR {
        return modules;
    }
    let Some(ldr) = (unsafe { safe_read_usize(peb + PEB_LDR_OFFSET) }) else {
        return modules;
    };
    if ldr < MODULE_WALK_MIN_PTR {
        return modules;
    }
    let list_head = ldr + PEB_LDR_IN_MEMORY_ORDER_LIST_OFFSET;
    let Some(mut node) = (unsafe { safe_read_usize(list_head) }) else {
        return modules;
    };
    let mut count = 0usize;
    while node != list_head && node >= MODULE_WALK_MIN_PTR && count < MODULE_WALK_MAX {
        let entry = node - LDR_ENTRY_IN_MEMORY_ORDER_LINKS_OFFSET;
        let base = unsafe { safe_read_usize(entry + LDR_ENTRY_DLL_BASE_OFFSET) }.unwrap_or(0);
        let size = unsafe { safe_read_usize(entry + LDR_ENTRY_SIZE_OF_IMAGE_OFFSET) }
            .map(|value| value & 0xffff_ffff)
            .unwrap_or(0);
        if base != 0 && size != 0 {
            modules.push((base, size, read_module_base_name(entry)));
        }
        let Some(next) = (unsafe { safe_read_usize(node) }) else {
            break;
        };
        if next == node {
            break;
        }
        node = next;
        count += 1;
    }
    modules
}

/// Host and non-x86-64 stub: no loader to walk.
#[cfg(not(all(windows, target_arch = "x86_64")))]
#[must_use]
pub fn loaded_modules() -> Vec<(usize, usize, String)> {
    Vec::new()
}

/// A module's `BaseDllName`, read one guarded unit at a time so a torn buffer only truncates it.
#[cfg(all(windows, target_arch = "x86_64"))]
fn read_module_base_name(entry: usize) -> String {
    let name_field = entry + LDR_ENTRY_BASE_DLL_NAME_OFFSET;
    let len_bytes = unsafe { safe_read_u16(name_field) }.unwrap_or(0) as usize;
    let Some(buffer) = (unsafe { safe_read_usize(name_field + UNICODE_STRING_BUFFER_OFFSET) })
    else {
        return String::new();
    };
    if buffer < MODULE_WALK_MIN_PTR || len_bytes == 0 {
        return String::new();
    }
    let wchars = (len_bytes / core::mem::size_of::<u16>()).min(MODULE_NAME_MAX_WCHARS);
    let mut units = Vec::with_capacity(wchars);
    for index in 0..wchars {
        match unsafe { safe_read_u16(buffer + index * core::mem::size_of::<u16>()) } {
            Some(unit) => units.push(unit),
            None => break,
        }
    }
    // Lossy only affects a diagnostic label, and must not error at fault time.
    String::from_utf16_lossy(&units)
}

/// `(name, offset)` for the first module in `modules` whose `[base, base + size)` holds `addr`.
#[must_use]
pub fn module_for_addr(addr: usize, modules: &[(usize, usize, String)]) -> Option<(&str, usize)> {
    modules.iter().find_map(|(base, size, name)| {
        addr.checked_sub(*base)
            .filter(|offset| *offset < *size)
            .map(|offset| (name.as_str(), offset))
    })
}

#[cfg(test)]
mod module_for_addr_tests {
    use super::module_for_addr;

    #[test]
    fn an_address_maps_to_the_module_holding_it() {
        let modules = vec![
            (0x1_4000_0000, 0x5dfd600, "eldenring.exe".to_owned()),
            (0x7ff8_0000_0000, 0x1000, "ntdll.dll".to_owned()),
        ];
        assert_eq!(
            module_for_addr(0x1_4000_1234, &modules),
            Some(("eldenring.exe", 0x1234))
        );
        assert_eq!(
            module_for_addr(0x7ff8_0000_0fff, &modules),
            Some(("ntdll.dll", 0xfff))
        );
        // One past the end, and below every base.
        assert_eq!(module_for_addr(0x7ff8_0000_1000, &modules), None);
        assert_eq!(module_for_addr(0x1000, &modules), None);
    }
}

/// Whether the UTF-16 string at `ptr` is exactly `ascii`, terminator included.
///
/// A fault-safe read per unit, so an unmapped or misread pointer answers `false`.
///
/// # Safety
///
/// `ptr` is a raw address in this process. Every unit is read through
/// [`safe_read_u16`], so an unmapped or misaligned address answers `false` instead of
/// faulting; what the caller must guarantee is that the address is not being freed or rewritten
/// by another thread while this walks it, since a fault-safe read is still a read of whatever is
/// there at the time.
pub unsafe fn wide_equals_ascii(ptr: usize, ascii: &[u8]) -> bool {
    // `usize::MIN` is zero, so the null check is the whole check.
    if ptr == 0 || ascii.is_empty() {
        return false;
    }
    for (idx, want) in ascii.iter().copied().enumerate() {
        let Some(unit) =
            (unsafe { crate::mem::safe_read_u16(ptr + idx * core::mem::size_of::<u16>()) })
        else {
            return false;
        };
        if unit != want as u16 {
            return false;
        }
    }
    matches!(
        unsafe { crate::mem::safe_read_u16(ptr + ascii.len() * core::mem::size_of::<u16>()) },
        Some(0)
    )
}

#[cfg(test)]
mod cstr_tests {
    use super::{PAGE_SIZE, cstr_walk};

    /// The two pointers that actually took Elden Ring down on 2026-08-23. Both non-null, which is
    /// the entire point: the guard they defeated was a null check.
    const CRASH_POINTERS: [usize; 2] = [0x0110_0001_0e05_acda, 0x0110_0001_07be_5e2c];

    /// A reader that models one mapped page at `base` whose contents start with `bytes`;
    /// everything outside that page is unmapped. The page is a full [`PAGE_SIZE`] because that is
    /// what mapping granularity means -- a stub page shorter than that would reject the
    /// page-bounded chunk the walk legitimately asks for, and test the stub rather than the code.
    fn one_page(base: usize, bytes: &[u8]) -> impl FnMut(usize, &mut [u8]) -> bool {
        let mut page = vec![0xffu8; PAGE_SIZE];
        page[..bytes.len()].copy_from_slice(bytes);
        move |at, out| {
            let Some(start) = at.checked_sub(base) else {
                return false;
            };
            let Some(end) = start.checked_add(out.len()) else {
                return false;
            };
            if end > page.len() {
                return false;
            }
            out.copy_from_slice(&page[start..end]);
            true
        }
    }

    #[test]
    fn an_unreadable_pointer_is_refused_rather_than_dereferenced() {
        for bad in CRASH_POINTERS {
            let mut never = |_: usize, _: &mut [u8]| false;
            assert_eq!(
                cstr_walk(bad, 255, &mut never),
                None,
                "a garbage non-null pointer must fail closed, not walk memory"
            );
        }
    }

    #[test]
    fn null_is_refused_before_any_read_is_attempted() {
        let mut reads = 0usize;
        let mut counting = |_: usize, _: &mut [u8]| {
            reads += 1;
            true
        };
        assert_eq!(cstr_walk(0, 255, &mut counting), None);
        assert_eq!(reads, 0, "null must short-circuit, not reach the reader");
    }

    #[test]
    fn a_terminated_string_comes_back_without_its_nul() {
        let page = b"lobby_key\0trailing junk".to_vec();
        let mut read = one_page(0x1_0000, &page);
        assert_eq!(
            cstr_walk(0x1_0000, 255, &mut read).as_deref(),
            Some(&b"lobby_key"[..])
        );
    }

    #[test]
    fn a_run_with_no_terminator_in_range_is_refused_not_truncated() {
        // one_page pads with 0xff, so nothing in range is a NUL.
        let mut read = one_page(0x1_0000, &[b'A'; 512]);
        assert_eq!(
            cstr_walk(0x1_0000, 64, &mut read),
            None,
            "no NUL within max_len is junk, and truncating it would launder junk into a value"
        );
    }

    #[test]
    fn a_string_at_the_end_of_a_mapped_page_survives_the_unmapped_neighbour() {
        // The string sits in the last bytes of the page, so a read that ran past the page end
        // would fail. Page-bounded chunking is what keeps this case readable.
        let tail = b"lobby_key\0";
        let mut page = vec![b'.'; PAGE_SIZE];
        page[PAGE_SIZE - tail.len()..].copy_from_slice(tail);
        let base = 0x1_0000;
        let mut read = one_page(base, &page);
        let at = base + PAGE_SIZE - tail.len();
        assert_eq!(
            cstr_walk(at, 255, &mut read).as_deref(),
            Some(&b"lobby_key"[..])
        );
    }
}
