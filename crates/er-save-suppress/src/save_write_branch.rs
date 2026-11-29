// Which write branch ran. `include!`d into `lib.rs`.
//
// `SaveLoad2::SLSaveSession`'s job body `FUN_142413d20` has two mutually exclusive write paths;
// these observers count which one a save took (the decompile says a save over an existing
// container patches in place). The choice is the body's own `if`/`else`, on the result of
// `FUN_1424171e0` (@line 114 of the decompile):
//
//   uVar4 = FUN_1424171e0(job+0x280, session, path);  // probe: is in-place viable?
//   FUN_142411ba0(job, uVar4);                        // publish into job+0x9c
//   iVar5 = FUN_142411880(job);                       // read it back out
//   if (iVar5 == 0) { FUN_142417810(job+0x281, ..) }  // -> full rebuild
//   else            { FUN_142418260(job+0x282, ..);   // -> per-block in-place,
//                     FUN_142418290(job+0x283, ..) }  //    once per supplied block
//
// `FUN_1424171e0` mounts the container already on disk at the save path and walks every
// block the request supplies, testing `entry.size + entry.padding >= needed`. It returns `6`
// when the mount succeeded and every block still fits, and `0` when the mount failed or any
// block outgrew its entry: the inverse of the writers' convention (0 = success, 6 = failure), so
// 0 from the probe means "in-place is not viable" and the rebuild is the fallback.
//
// The probe mounts the original save path, so a write-open redirect diverts the writers, not the
// probe (`INFERRED` from the code, not measured).
//
// Both are pure observers: forward, count, return the callee's value unchanged.

/// `FUN_142417810` -- the full container rebuild branch, the `iVar5 == 0` arm. One
/// whole-buffer write from offset 0 after reading back every block the request did not
/// supply. Expected to be rare (a block outgrew its entry, or no usable container).
///
/// Four register arguments, nothing on the stack: its only call site `0x142414108` is
/// `lea rcx,[rbx+0x281]; mov rdx,[rbx+0xe0]; lea r8,[rbp-1]; xor r9d,r9d; call` with no write to
/// `[rsp+0x20]`, so it goes through the shared union.
#[cfg(windows)]
const SAVE_WRITE_FULL_REBUILD_RVA: usize = 0x2417810;

/// `FUN_142418290` -- the per-block in-place patcher, the `else` arm. Called once per supplied
/// block: `OpenFile` -> `Seek(entry.dataOffset)` -> `WriteBytes(block)` -> maybe rewrite the
/// 0x20-byte entry header -> `Seek(0,END)` -> close.
///
/// Five arguments, the fifth on the stack: its call site `0x142414286` writes `mov [rsp+0x20],
/// r12` before the `call`, and the callee keeps it (`local_1a8 = param_5`) and, when non-null,
/// writes two qwords through it at the end of a successful write. A four-argument union
/// dispatcher would hand it a stray stack value to write through, so it gets its own `MhHook`
/// with a five-argument type.
#[cfg(windows)]
const SAVE_WRITE_IN_PLACE_RVA: usize = 0x2418290;

/// Both writers' "the write did not happen" code: `uVar13 = 6` on every failure path of
/// `FUN_142418290`, and the open/write/short-write failure of `FUN_142417810`. A missing-trampoline
/// observer returns it, because 0 means success to `FUN_142411ba0`/`FUN_142411880`. Ungated so the
/// host tests can assert it.
const SAVE_WRITE_FAILED_RESULT: usize = 6;

// Both write branches open `push rbp; push rsi; push rdi; push r12; push r13; push r14;
// push r15` -- seven whole instructions before MinHook's 5-byte window closes, no relative branch.
// They diverge at byte 12, the frame pointer: the rebuild takes `lea rbp,[rsp-0x60]`, the patcher
// `lea rbp,[rsp-0xd0]`. Assembled from those named instructions by `build.rs`.
include!(concat!(
    env!("OUT_DIR"),
    "/generated_save_write_branch_prologues.rs"
));

/// `FUN_142418290`'s real shape: the fifth argument (`[rsp+0x28]` on entry) is forwarded at
/// `[rsp+0x20]` of our call, the same qword the callee writes through undetoured.
#[cfg(windows)]
type SaveWriteInPlaceFn = unsafe extern "system" fn(usize, usize, usize, usize, usize) -> usize;

#[cfg(windows)]
static ORIG_SAVE_WRITE_FULL_REBUILD: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static ORIG_SAVE_WRITE_IN_PLACE: AtomicUsize = AtomicUsize::new(0);

/// Entries into `FUN_142417810`, the full container rebuild.
static WRITE_FULL_REBUILD_CALLS: AtomicU64 = AtomicU64::new(0);
/// Entries into `FUN_142418290`, the per-block in-place patcher. Climbs once per supplied
/// block, not once per save.
static WRITE_IN_PLACE_CALLS: AtomicU64 = AtomicU64::new(0);
/// Observers bound (0..=2). At zero, both counters above read 0 because nothing watched.
static WRITE_BRANCH_OBSERVERS_INSTALLED: AtomicUsize = AtomicUsize::new(0);
/// Write-branch observer entries that found no trampoline and reported failure to the game
/// (unreachable: stored before enabling; counted because the write does not happen).
static WRITE_BRANCH_NO_TRAMPOLINE: AtomicU64 = AtomicU64::new(0);

/// Write-branch observers bound (0..=2). Read this before either call counter.
pub fn write_branch_observers_installed() -> usize {
    WRITE_BRANCH_OBSERVERS_INSTALLED.load(Ordering::SeqCst)
}

/// Completed entries into `FUN_142417810`, the full container rebuild: one whole-buffer write from
/// offset 0, when a block outgrew its entry or no usable container was on disk. The decompile says
/// it is rare in the steady state; non-zero on an ordinary repeat save contradicts that.
pub fn write_full_rebuild_calls() -> u64 {
    WRITE_FULL_REBUILD_CALLS.load(Ordering::SeqCst)
}

/// Completed entries into `FUN_142418290`, the per-block in-place write branch. Once per supplied
/// block, so the two counters compare only as zero/non-zero.
pub fn write_in_place_calls() -> u64 {
    WRITE_IN_PLACE_CALLS.load(Ordering::SeqCst)
}

/// Write-branch observer entries that found no trampoline and reported failure (6) to the game:
/// nothing written, nothing corrupted, but the save did not happen.
pub fn write_branch_no_trampoline() -> u64 {
    WRITE_BRANCH_NO_TRAMPOLINE.load(Ordering::SeqCst)
}

/// Observer on `FUN_142417810`, the full container rebuild write branch. Counts after the call
/// (a rebuild that completed) and returns the callee's result untouched.
#[cfg(windows)]
unsafe extern "system" fn save_write_full_rebuild_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let orig = ORIG_SAVE_WRITE_FULL_REBUILD.load(Ordering::SeqCst);
    if orig == 0 {
        // Unreachable once bound. 0 means success to the job body, so report the writers' own
        // failure code; the file is untouched.
        WRITE_BRANCH_NO_TRAMPOLINE.fetch_add(1, Ordering::SeqCst);
        log_message(format_args!(
            "suppress: BUG -- full-rebuild write observer ran with no trampoline; reporting \
             'write failed' ({SAVE_WRITE_FAILED_RESULT}) to the game. NOTHING was written"
        ));
        return SAVE_WRITE_FAILED_RESULT;
    }
    let original: UnionFn = unsafe { core::mem::transmute(orig) };
    let ret = unsafe { original(a, b, c, d) };
    WRITE_FULL_REBUILD_CALLS.fetch_add(1, Ordering::SeqCst);
    ret
}

/// Observer on `FUN_142418290`, the per-block in-place write branch. All five arguments forwarded
/// (see [`SAVE_WRITE_IN_PLACE_RVA`]); result untouched.
#[cfg(windows)]
unsafe extern "system" fn save_write_in_place_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
) -> usize {
    let orig = ORIG_SAVE_WRITE_IN_PLACE.load(Ordering::SeqCst);
    if orig == 0 {
        // Same reasoning as the rebuild observer: 0 would claim the block was patched.
        WRITE_BRANCH_NO_TRAMPOLINE.fetch_add(1, Ordering::SeqCst);
        log_message(format_args!(
            "suppress: BUG -- in-place write observer ran with no trampoline; reporting \
             'write failed' ({SAVE_WRITE_FAILED_RESULT}) to the game. NOTHING was written"
        ));
        return SAVE_WRITE_FAILED_RESULT;
    }
    let original: SaveWriteInPlaceFn = unsafe { core::mem::transmute(orig) };
    let ret = unsafe { original(a, b, c, d, e) };
    WRITE_IN_PLACE_CALLS.fetch_add(1, Ordering::SeqCst);
    ret
}

/// Bind the two write-branch observers. Returns how many bound (0..=2).
///
/// Each is attempted independently and neither aborts or disarms anything; a failure is logged and
/// counted out through [`write_branch_observers_installed`]. `FUN_142417810` rides the union;
/// `FUN_142418290` gets its own five-argument `MhHook` (see the RVA docs).
#[cfg(windows)]
fn install_write_branch_observers() -> usize {
    let mut bound = 0_usize;

    if let Some(address) = verify_for_hook(
        SAVE_WRITE_FULL_REBUILD_RVA,
        SAVE_WRITE_FULL_REBUILD_SIG,
        SAVE_WRITE_FULL_REBUILD_SIG_MASK,
        "SaveWriteFullRebuild",
    ) {
        match unsafe {
            register_union_hook(
                address,
                save_write_full_rebuild_hook as UnionFn,
                &ORIG_SAVE_WRITE_FULL_REBUILD,
            )
        } {
            Ok(()) => bound += 1,
            Err(status) => log_message(format_args!(
                "suppress: full-rebuild write observer union registration @0x{address:x} failed: \
                 {status:?} -- saving is unaffected, this run just cannot say whether the full \
                 rebuild ran"
            )),
        }
    }

    if let Some(address) = verify_for_hook(
        SAVE_WRITE_IN_PLACE_RVA,
        SAVE_WRITE_IN_PLACE_SIG,
        SAVE_WRITE_IN_PLACE_SIG_MASK,
        "SaveWriteInPlace",
    ) {
        match unsafe { MhHook::new(address as *mut c_void, save_write_in_place_hook as *mut c_void) }
        {
            Ok(hook) => {
                ORIG_SAVE_WRITE_IN_PLACE.store(hook.trampoline() as usize, Ordering::SeqCst);
                match unsafe { hook.queue_enable() } {
                    Ok(()) => match unsafe { MH_ApplyQueued() } {
                        MH_STATUS::MH_OK => bound += 1,
                        status => {
                            ORIG_SAVE_WRITE_IN_PLACE.store(0, Ordering::SeqCst);
                            log_message(format_args!(
                                "suppress: in-place write observer MH_ApplyQueued failed: \
                                 {status:?} -- saving is unaffected, this run just cannot say \
                                 whether the in-place patcher ran"
                            ));
                        }
                    },
                    Err(status) => {
                        ORIG_SAVE_WRITE_IN_PLACE.store(0, Ordering::SeqCst);
                        log_message(format_args!(
                            "suppress: in-place write observer queue_enable failed: {status:?} -- \
                             saving is unaffected, this run just cannot say whether the in-place \
                             patcher ran"
                        ));
                    }
                }
            }
            Err(status) => log_message(format_args!(
                "suppress: in-place write observer MhHook::new @0x{address:x} failed: {status:?} \
                 -- saving is unaffected, this run just cannot say whether the in-place patcher ran"
            )),
        }
    }

    WRITE_BRANCH_OBSERVERS_INSTALLED.store(bound, Ordering::SeqCst);
    bound
}
