use std::{
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    time::Instant,
};

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, ffi::*, hooks::*, telemetry::*};

use super::*;

pub(crate) fn autoload_phase_elapsed_ms() -> u64 {
    let elapsed = AUTOLOAD_PHASE_EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis();
    if elapsed > U64_MAX_AS_U128 {
        u64::MAX
    } else {
        elapsed as u64
    }
}
pub(crate) fn reset_phase_timer(timer: &AtomicU64) {
    timer.store(autoload_phase_elapsed_ms(), Ordering::SeqCst);
}
pub(crate) fn phase_elapsed_ms(timer: &AtomicU64) -> u64 {
    let started = timer.load(Ordering::SeqCst);
    if started == PHASE_TIMER_UNSET_MS {
        reset_phase_timer(timer);
        PHASE_TIMER_ZERO_MS
    } else {
        autoload_phase_elapsed_ms().saturating_sub(started)
    }
}
pub(crate) fn own_stepper_enter_menu_build_phase() {
    OWN_STEPPER_MENU_BUILD_WAITS.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    reset_phase_timer(&OWN_STEPPER_MENU_BUILD_STARTED_MS);
    OWN_STEPPER_PHASE.store(OWN_STEPPER_PHASE_MENU_BUILD, Ordering::SeqCst);
}
pub(crate) fn own_stepper_menu_build_timed_out() -> bool {
    phase_elapsed_ms(&OWN_STEPPER_MENU_BUILD_STARTED_MS) >= OWN_STEPPER_MENU_BUILD_WAIT_MAX
}
pub(crate) fn own_stepper_menu_build_elapsed_ms() -> u64 {
    phase_elapsed_ms(&OWN_STEPPER_MENU_BUILD_STARTED_MS)
}
pub(crate) fn own_stepper_enter_s2_phase(phase: usize) {
    OWN_STEPPER_S2_WAITS.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    reset_phase_timer(&OWN_STEPPER_S2_PHASE_STARTED_MS);
    OWN_STEPPER_PHASE.store(phase, Ordering::SeqCst);
}
pub(crate) fn own_stepper_s2_timed_out() -> bool {
    phase_elapsed_ms(&OWN_STEPPER_S2_PHASE_STARTED_MS) >= OWN_STEPPER_S2_PHASE_MAX
}
pub(crate) fn own_stepper_s2_elapsed_ms() -> u64 {
    phase_elapsed_ms(&OWN_STEPPER_S2_PHASE_STARTED_MS)
}
/// Multi-frame cold char-mount drive (gated, save-safe). Sequence (worker registered): build+register
/// the FD4 stream worker (0xb0c550 stub) so the scheduler ticks it and drains the save-IO read; set
/// the slot; Preview 0x67c7e0 (b80=1 + starts the iodev read); poll 0x67a480 each frame until
/// GameMan+0xb80==3 (the make-or-break -- the registered+ticked worker draining the read); then
/// deserialize 0x67c590 (mounts GameMan+0xc30=real map + applies the char to PlayerGameData).
/// No SetState / no save write. dump_load_correctness verifies the mounted char.
///
/// Addresses in this doc are 2.7.2.0 rvas. The RE notes inside the body cite 1.16.2 addresses
/// (the build they were measured on) unless they say 2.7.2.0; the code resolves only the named
/// `_RVA` constants, which are 2.7.2.0.
pub(crate) unsafe fn cold_char_mount_drive(base: usize, gm: usize, want_slot: i32, n: u64) {
    const PHASE_INIT: usize = 0;
    const PHASE_LANE: usize = 1;
    const PHASE_POLL: usize = 2;
    const PHASE_DESER: usize = 3;
    const PHASE_DONE: usize = 4;
    const STUB_FILL: u8 = 0;
    const POLL_ARG: u8 = 0;
    const B80_RESIDENT: i32 = 3;
    const B80_IDLE: i32 = 0;
    // A worker-drained read goes resident within a handful of frames; 240 (~4s) separates drained
    // from stuck.
    const MOUNT_POLL_MAX: usize = 240;
    const LOG_INTERVAL: usize = 30;
    const WAIT_INC: usize = 1;
    static MOUNT_PHASE: AtomicUsize = AtomicUsize::new(PHASE_INIT);
    pub(crate) use er_telemetry_core::counters::MOUNT_WAITS;
    // Fire the warm FD4 worker-kick (2.7.2.0 0x67c7e0) at most once per process.
    pub(crate) use er_telemetry_core::counters::WARM_KICK_FIRED;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if gm == null {
        return;
    }
    let read_i32 = |off: usize| unsafe { *((gm + off) as *const i32) };
    let iodev_summary = || -> (usize, usize, usize) {
        let iodev = er_game_base::mem::read_global_ptr(base, IODEV_GLOBAL_RVA, "IODEV_GLOBAL_RVA");
        if iodev == null {
            (null, null, null)
        } else {
            unsafe {
                (
                    *((iodev + IODEV_INFLIGHT_10_OFFSET) as *const usize),
                    *((iodev + IODEV_REQHANDLE_18_OFFSET) as *const usize),
                    *((iodev + IODEV_REQHANDLE_20_OFFSET) as *const usize),
                )
            }
        }
    };
    let phase = MOUNT_PHASE.load(Ordering::SeqCst);
    // Publish phase+1 so the readiness watcher sees terminal completion (PHASE_DONE -> 5).
    COLD_CHAR_MOUNT_PHASE_PUB.store(phase + 1, Ordering::SeqCst);
    if phase == PHASE_INIT {
        const SLOT_MIN: i32 = 0;
        if want_slot < SLOT_MIN {
            append_autoload_debug(format_args!(
                "cold-char-mount: needs an EXPLICIT slot (slot={want_slot}); set slot=N in er-quickload-own-stepper.txt -- ABORT (no-write)"
            ));
            MOUNT_PHASE.store(PHASE_DONE, Ordering::SeqCst);
            return;
        }
        // (-2) Sign-in force. The SaveLoad2 storage-select op ctor (1.16.1 dump 0x14240f1b0) builds
        // its runnable only if the sign-in check passes and the user index is <= 3; cold, both fail and
        // the load FSM parks at idx 0x16 (the b80 wall). Patch the two gate fns (deobf-verified
        // entries) to act as user 0, before the submit. In-memory code patch only.
        apply_signin_force(base);
        // (-1.5) Read-only source probe for a public requestLoad (1.16.2 0x14240ac00), whose
        // builder crashed cold on invalid sources: SLLoadContent *0x143d8e3f8, the main heap
        // allocator *0x143d8e380 (2.7.2.0; 1.16.2 GLOBAL_MainHeapAllocator, 1821 xrefs,
        // GameMan::WriteSaveToSlot derefs `->_vfptr->AllocateAligned`), and owner+8.
        const SLLOADCONTENT_SRC_RVA: usize = 0x3d8e3f8;
        let src1 = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                SLLOADCONTENT_SRC_RVA,
                "SLLOADCONTENT_SRC_RVA",
            ))
        }
        .unwrap_or(null);
        let src2 = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                GLOBAL_MAIN_HEAP_ALLOCATOR_RVA,
                "GLOBAL_MAIN_HEAP_ALLOCATOR_RVA",
            ))
        }
        .unwrap_or(null);
        let owner_probe =
            er_game_base::mem::read_global_ptr(base, IODEV_GLOBAL_RVA, "IODEV_GLOBAL_RVA");
        let owner8 = if owner_probe != null {
            unsafe { safe_read_usize(owner_probe + 8) }.unwrap_or(null)
        } else {
            null
        };
        append_autoload_debug(format_args!(
            "cold-char-mount: SOURCE-PROBE SLLoadContent[*rva 0x{SLLOADCONTENT_SRC_RVA:x}]=0x{src1:x} src2[*rva 0x{GLOBAL_MAIN_HEAP_ALLOCATOR_RVA:x}]=0x{src2:x} owner=0x{owner_probe:x} owner8=0x{owner8:x} (non-null source needed for a safe public requestLoad)"
        ));
        // SLSYS probe (read-only): is the SaveLoad2 SLSystemImpl's session manager built cold? A null
        // manager means requestLoad derefs null (SaveLoad2 initialize would be needed first).
        // *0x14485a0b8 (2.7.2.0) = SLSystemImpl ptr (Ghidra-confirmed); +0x8 = SLSessionManager;
        // +0x10 = device/result table; +0x19 = manager-ready flag.
        const SLSYSTEMIMPL_PTR_RVA: usize = RuntimeGlobalRva::SaveLoad2SlSystemImpl as usize;
        let sysimpl = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                SLSYSTEMIMPL_PTR_RVA,
                "SLSYSTEMIMPL_PTR_RVA",
            ))
        }
        .unwrap_or(null);
        let (sl_mgr, sl_tbl, sl_ready) = if sysimpl != null {
            let m = unsafe { safe_read_usize(sysimpl + 0x8) }.unwrap_or(null);
            let t = unsafe { safe_read_usize(sysimpl + 0x10) }.unwrap_or(null);
            let r = unsafe { safe_read_usize(sysimpl + 0x18) }.unwrap_or(0);
            // +0x19 is a byte within the +0x18 qword (manager-ready flag).
            (m, t, (r >> 8) & 0xff)
        } else {
            (null, null, 0xff)
        };
        append_autoload_debug(format_args!(
            "cold-char-mount: SLSYS-PROBE SLSystemImpl[*rva 0x{SLSYSTEMIMPL_PTR_RVA:x}]=0x{sysimpl:x} sessionMgr[+0x8]=0x{sl_mgr:x} table[+0x10]=0x{sl_tbl:x} ready[+0x19]={sl_ready} (sessionMgr=0 => requestLoad null-derefs = need SaveLoad2 initialize first = NARROW menu-free fix; built+ready => deeper dead end)"
        ));
        // (-1) Set the save-file path/name on the container so the device read returns real bytes.
        // The native Continue handler runs this slot-mgr peek 0x140679d50 (2.7.2.0) before the load:
        // reads the [GameDataMan+0x8] container, sync-reads the save path token 0x47054, copies the
        // name to container+0x94, sets GameMan+0xe70=1. Without it the read is empty
        // (c30=0xffffffff). No save write.
        const SLOT_MGR_PEEK_RVA: usize = 0x679d50;
        let peek: unsafe extern "system" fn() = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(SLOT_MGR_PEEK_RVA, "SLOT_MGR_PEEK_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        unsafe { peek() };
        append_autoload_debug(format_args!(
            "cold-char-mount: slot-mgr peek 0x{:x}() -> set save-file path before mount (GameMan+0xe70 ready)",
            er_game_base::mem::game_data_addr(base, SLOT_MGR_PEEK_RVA, "SLOT_MGR_PEEK_RVA")
        ));
        // (0) The FD4 IO subsystem (pool/task/iodev) is present and clean cold (snapshot-proven);
        // 2.7.2.0 0x67c500 fails only because its slot-check (1.16.2 0x140261cd0) reads
        // [ProfileSummary+8+slot]==0. Set that byte via activate (2.7.2.0 0x140262260). In-memory flag.
        const SLOT_ACTIVE_BYTE_BASE: usize = 0x8;
        let game_data_man = game_data_man_ptr_or_null();
        let profile_summary = if game_data_man != null {
            unsafe { *((game_data_man + SLOT_MANAGER_CONTAINER_OFFSET) as *const usize) }
        } else {
            null
        };
        if profile_summary != null {
            let activate: unsafe extern "system" fn(usize, i32) = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(
                        PROFILE_SLOT_ACTIVATE_RVA,
                        "PROFILE_SLOT_ACTIVATE_RVA",
                    ) {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            unsafe { activate(profile_summary, want_slot) };
            let abyte = unsafe {
                *((profile_summary + SLOT_ACTIVE_BYTE_BASE + want_slot as usize) as *const u8)
            };
            append_autoload_debug(format_args!(
                "cold-char-mount: ACTIVATE 0x{:x}(profile=0x{profile_summary:x}, slot={want_slot}) -> [profile+8+{want_slot}]={abyte} (so the LoadSaveData 0x{B80_LOAD_SAVE_DATA_INITIATOR_RVA:x} slot-check passes)",
                er_game_base::mem::game_data_addr(
                    base,
                    PROFILE_SLOT_ACTIVATE_RVA,
                    "PROFILE_SLOT_ACTIVATE_RVA"
                )
            ));
        } else {
            append_autoload_debug(format_args!(
                "cold-char-mount: ProfileSummary null (gdm=0x{game_data_man:x}) -- cannot ACTIVATE; LoadSaveData 0x{B80_LOAD_SAVE_DATA_INITIATOR_RVA:x} will fail its slot-check"
            ));
        }
        // (1) build + register the FD4 stream worker so the scheduler ticks it (drains the read).
        let stub: &'static mut [u8; SYNTHETIC_STEP_THIS_SIZE] =
            Box::leak(Box::new([STUB_FILL; SYNTHETIC_STEP_THIS_SIZE]));
        let stub_ptr = stub.as_mut_ptr() as usize;
        unsafe {
            *((stub_ptr + SYNTHETIC_STEP_STATE_OFFSET) as *mut i32) = WORLD_WORKER_BUILD_STATE
        };
        let worker_build: unsafe extern "system" fn(usize) -> usize = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(WORLD_WORKER_BUILD_RVA, "WORLD_WORKER_BUILD_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        unsafe { worker_build(stub_ptr) };
        let worker = crate::runtime_heap_allocator_ptr_or_null();
        // (1.5) Device mount/bind. Static inference: the save IO device is unmounted cold
        // ([iodev+0x40]==0, the ready flag the async router 0x140e6eb80 tests; [iodev+0x30]==
        // 0xffffffff, no OS handle), so the full read completes empty (b80 2->0). The native
        // title->Continue boot binds it via mount 0x140e6e8d0(iodev). Log the device state, mount,
        // log again. The mount is guarded by 0x14240acd0([0x143d872e0]), which needs the IO worker
        // registry [0x144843038+0x18]!=0. It opens a handle and registers read paths only.
        let iodev_before =
            er_game_base::mem::read_global_ptr(base, IODEV_GLOBAL_RVA, "IODEV_GLOBAL_RVA");
        let registry = unsafe {
            *((er_game_base::mem::game_data_addr(
                base,
                IO_WORKER_REGISTRY_RVA,
                "IO_WORKER_REGISTRY_RVA",
            )) as *const usize)
        };
        let reg_count = if registry != null {
            unsafe { *((registry + IO_WORKER_REGISTRY_COUNT_18_OFFSET) as *const u32) }
        } else {
            0
        };
        let read_dev = |iodev: usize| -> (u8, usize) {
            if iodev == null {
                (0, null)
            } else {
                unsafe {
                    (
                        *((iodev + IODEV_READY_FLAG_40_OFFSET) as *const u8),
                        *((iodev + IODEV_OS_HANDLE_30_OFFSET) as *const usize),
                    )
                }
            }
        };
        let (dev40_before, dev30_before) = read_dev(iodev_before);
        // The getter returns (lazily creating) the iodev the native boot passes to the mount.
        let iodev_getter: unsafe extern "system" fn() -> usize = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(IODEV_GETTER_RVA, "IODEV_GETTER_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let iodev = unsafe { iodev_getter() };
        let mount: unsafe extern "system" fn(usize) -> u8 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(IODEV_MOUNT_OPEN_RVA, "IODEV_MOUNT_OPEN_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let mount_al = if iodev != null {
            unsafe { mount(iodev) }
        } else {
            0
        };
        let (dev40_after, dev30_after) = read_dev(iodev);
        append_autoload_debug(format_args!(
            "cold-char-mount: MOUNT 0x{:x}(iodev=0x{iodev:x}) al={mount_al} | registry=0x{registry:x} reg_count={reg_count} | dev40 {dev40_before}->{dev40_after} dev30 0x{dev30_before:x}->0x{dev30_after:x} (al=1 & dev40->nonzero = device bound; submit should now route to the BOUND read)",
            er_game_base::mem::game_data_addr(base, IODEV_MOUNT_OPEN_RVA, "IODEV_MOUNT_OPEN_RVA")
        ));
        // Worker-gate diagnostic: b80 2->0 in one frame means the enqueue 0x14240e420 discarded
        // the request. Its two discard gates: [worker+0x19]!=0 (no-accept/shutdown byte), or the
        // registry intrusive list [registry+0x28] lacks the caller's key (0x141ee1240).
        // reg_list_empty when [[+0x28]]==[+0x28].
        let worker_mgr = er_game_base::mem::read_global_ptr(
            base,
            FD4_IO_WORKER_MGR_RVA,
            "FD4_IO_WORKER_MGR_RVA",
        );
        let worker_noaccept = if worker_mgr != null {
            unsafe { *((worker_mgr + FD4_IO_WORKER_NOACCEPT_19_OFFSET) as *const u8) }
        } else {
            0xff
        };
        let io_pool = unsafe {
            *((er_game_base::mem::game_data_addr(base, FD4_IO_POOL_RVA, "FD4_IO_POOL_RVA"))
                as *const usize)
        };
        let reg_list_node = if registry != null {
            unsafe { *((registry + IO_WORKER_REGISTRY_LIST_28_OFFSET) as *const usize) }
        } else {
            null
        };
        let reg_list_first = if reg_list_node != null {
            unsafe { *(reg_list_node as *const usize) }
        } else {
            null
        };
        append_autoload_debug(format_args!(
            "cold-char-mount: WORKER-GATE worker_mgr=0x{worker_mgr:x} noaccept[+0x19]={worker_noaccept} io_pool=0x{io_pool:x} reg_list_node=0x{reg_list_node:x} reg_list_first=0x{reg_list_first:x} reg_list_empty={} (noaccept!=0 OR list_empty => the enqueue DISCARDS the read)",
            reg_list_node == reg_list_first
        ));
        // Worker queue snapshot, compared after submit: a change in [worker+0x8]/[worker+0x10]
        // means enqueued; none means discarded at a gate in 0x14240e420.
        let read_q = |off: usize| -> usize {
            if worker_mgr != null {
                unsafe { *((worker_mgr + off) as *const usize) }
            } else {
                null
            }
        };
        let q8_before = read_q(FD4_IO_WORKER_QUEUE_08_OFFSET);
        let q10_before = read_q(FD4_IO_WORKER_QUEUE_10_OFFSET);
        // Also deref them: if they are fixed intrusive-list sentinels, only sentinel.next moves.
        let qd8_before = unsafe { safe_read_usize(q8_before) }.unwrap_or(null);
        let qd10_before = unsafe { safe_read_usize(q10_before) }.unwrap_or(null);
        // (1.75) The save directory cannot be set before submit: [iodev+0x20] is 0 until submit
        // makes it the request handle io20 (runtime), and the live opcode-0x17/0x18 handler
        // 0x140e6ded0 calls setter 0x14240a2a0 with rcx=[this+0x20] on a transient per-request
        // command object (the pump 0x140e6e080 bails when [this+0x20]==0), passing a raw char16_t*
        // in r8 (static). The request ctor 0x14240a850 forwards rdx to copy-ctor 0x1424085b0.
        // Logged here to confirm the timing.
        let path_db_cold = if iodev != null {
            unsafe { safe_read_usize(iodev + IODEV_REQHANDLE_20_OFFSET) }.unwrap_or(null)
        } else {
            null
        };
        append_autoload_debug(format_args!(
            "cold-char-mount: SAVE-DIR pre-submit path_db=[iodev+0x20]=0x{path_db_cold:x} (expected 0 pre-submit; the request/path-DB only exists AFTER submit -- pre-submit setter is REFUTED, see bd)"
        ));
        // (2) Set the slot, then submit the full save read (b80=2). Preview+LoadSaveData leaves
        // only metadata resident (0x67b290 then "succeeds" with c30 at the default map).
        // GameMan+0xb78 is written before set_save_slot because resolver 0x1406793c0 reads that
        // selector (without it b80 reaches 3 on the wrong buffer). PHASE_POLL co-drives lane+poll
        // until b80 is resident.
        unsafe { *((gm + GAME_MAN_SLOT_SELECT_B78_OFFSET) as *mut i32) = want_slot };
        let b78 = read_i32(GAME_MAN_SLOT_SELECT_B78_OFFSET);
        let set_save_slot: unsafe extern "system" fn(i32) = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(
                    FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
                    "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA",
                ) {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        unsafe { set_save_slot(want_slot) };
        let submit: unsafe extern "system" fn(i32) -> i32 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(
                    B80_FULL_LOAD_INITIATOR_RVA,
                    "B80_FULL_LOAD_INITIATOR_RVA",
                ) {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        // Not `submit(want_slot)`: the argument is a flag the game always passes as 0, and the
        // slot was already set by `set_save_slot` above. See `B80_FULL_LOAD_SUBMIT_FLAG`.
        let sret = unsafe { submit(B80_FULL_LOAD_SUBMIT_FLAG) };
        let (io10, io18, io20) = iodev_summary();
        let q8_after = read_q(FD4_IO_WORKER_QUEUE_08_OFFSET);
        let q10_after = read_q(FD4_IO_WORKER_QUEUE_10_OFFSET);
        let qd8_after = unsafe { safe_read_usize(q8_after) }.unwrap_or(null);
        let qd10_after = unsafe { safe_read_usize(q10_after) }.unwrap_or(null);
        append_autoload_debug(format_args!(
            "cold-char-mount: FULL-INIT slot={want_slot} b78={b78} worker=0x{worker:x} submit_ret={sret} b80={} io10=0x{io10:x} io18=0x{io18:x} io20=0x{io20:x} | q8 0x{q8_before:x}->0x{q8_after:x} [q8] 0x{qd8_before:x}->0x{qd8_after:x} q10 0x{q10_before:x}->0x{q10_after:x} [q10] 0x{qd10_before:x}->0x{qd10_after:x} (any change=ENQUEUED; none=DISCARDED) -> POLL",
            read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET)
        ));
        // (2.4) Save-dir read-only verify. The worker (SLLoadSession::_Func02 0x142410cd0) ->
        // name-builder FUN_14240d5b0 -> slot-3 0x142410c60 reads the dir std::u16string from
        // [SLLoadSession+0xe0] == io18: data/SSO at io18+0xe8, size io18+0xf8, cap io18+0x100
        // (cap>=8 => heap ptr). Empty => builder ret 0 => _Func02 code 8 => no open.
        if io18 != null {
            let dir_size = unsafe { safe_read_usize(io18 + 0xf8) }.unwrap_or(0);
            let dir_cap = unsafe { safe_read_usize(io18 + 0x100) }.unwrap_or(0);
            let dir_data_ptr = if dir_cap >= 8 {
                unsafe { safe_read_usize(io18 + 0xe8) }.unwrap_or(null)
            } else {
                io18 + 0xe8
            };
            let first8 = if dir_data_ptr != null {
                unsafe { safe_read_usize(dir_data_ptr) }.unwrap_or(0)
            } else {
                0
            };
            append_autoload_debug(format_args!(
                "cold-char-mount: SAVE-DIR VERIFY io18=0x{io18:x} dir@+0xe8 size={dir_size} cap={dir_cap} data=0x{dir_data_ptr:x} first8=0x{first8:x} (size==0/first8==0 => EMPTY dir = the cold wall: slot-3 returns empty -> name-builder ret 0 -> code 8 -> no open)"
            ));
        }
        // (2.5) Post-submit save-directory install. With the path-DB's slot-0 directory unset the
        // worker formats a bare `.sl2` that fails to open. The live Continue boot fills it via the
        // opcode-0x17/0x18 pump handler 0x140e6ded0, which the cold path never dispatches, so its two
        // native steps are replayed on the live io20 (=[iodev+0x20]) in this same task invocation,
        // before the worker drains. A path past REQ_DIR_SANE_MAX_CU is rejected as a wrong offset.
        const REQ_DIR_SANE_MAX_CU: usize = 320;
        let decode_u16 = |data: usize, size: usize| -> String {
            let mut s = String::new();
            if data != null && size != 0 && size <= REQ_DIR_SANE_MAX_CU {
                let words = size.div_ceil(4);
                'decode: for w in 0..words {
                    let Some(word) = (unsafe { safe_read_usize(data + w * 8) }) else {
                        break;
                    };
                    for b in 0..4 {
                        let cu = ((word >> (b * 16)) & 0xffff) as u16;
                        if cu == 0 || w * 4 + b >= size {
                            break 'decode;
                        }
                        s.push(char::from_u32(cu as u32).unwrap_or('?'));
                    }
                }
            }
            s
        };
        // Build `<userdata>/EldenRing/<steamid>/` into a stack-resident MSVC stateful-allocator
        // u16string wrapper (allocator@+0, data@+0x08, size@+0x18, cap@+0x20). The builder expects a
        // constructed empty string: arena allocator at +0, cap=7 (empty SSO). [u64;8] is 8-aligned.
        let mut wrapper = [0u64; 8];
        let wbase = wrapper.as_mut_ptr() as usize;
        let alloc_getter: unsafe extern "system" fn() -> usize = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(SAVE_DIR_ALLOC_GETTER_RVA, "SAVE_DIR_ALLOC_GETTER_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let allocator = unsafe { alloc_getter() };
        unsafe {
            *((wbase + U16STRING_ALLOC_OFFSET) as *mut usize) = allocator;
            *((wbase + U16STRING_CAP_OFFSET) as *mut usize) = U16STRING_SSO_CAP;
        }
        // Two frames down the builder calls through the qword at 0x143b48ff0 (0x140e8d550 ->
        // 0x140e8d510 -> `MOV RAX,[0x143b48ff0]; CALL RAX`), so a null there is `CALL 0`.
        let steam_id_call_slot = unsafe {
            safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                STEAM_ID_ACCESSOR_CALL_SLOT_RVA,
                "STEAM_ID_ACCESSOR_CALL_SLOT_RVA",
            ))
        }
        .unwrap_or(null);
        if steam_id_call_slot != null && allocator != null {
            let builder: unsafe extern "system" fn(usize) = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(SAVE_DIR_BUILDER_RVA, "SAVE_DIR_BUILDER_RVA") {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            unsafe { builder(wbase) };
        }
        let dir_cap = unsafe { *((wbase + U16STRING_CAP_OFFSET) as *const usize) };
        let dir_size = unsafe { *((wbase + U16STRING_SIZE_OFFSET) as *const usize) };
        let dir_data = if dir_cap >= 8 {
            unsafe { *((wbase + U16STRING_DATA_OFFSET) as *const usize) }
        } else {
            wbase + U16STRING_DATA_OFFSET
        };
        let built_text = decode_u16(dir_data, dir_size);
        append_autoload_debug(format_args!(
            "cold-char-mount: SAVE-DIR BUILD steam_id_call_slot=0x{steam_id_call_slot:x} allocator=0x{allocator:x} cap={dir_cap} size={dir_size} data=0x{dir_data:x} text=\"{built_text}\" (size>0 & real path = builder works cold = hypothesis-1 handler-never-ran; size=0 = Steam not live cold = hypothesis-2)"
        ));
        // The setter copies our buffer into the slot entry's std::u16string at entry+0xb0 (via
        // 0x14240dce0), so the stack wrapper can be dropped.
        let setter: unsafe extern "system" fn(usize, i32, usize) = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(SAVE_DIR_SETTER_RVA, "SAVE_DIR_SETTER_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let set_fired =
            io20 != null && dir_data != null && dir_size > 0 && dir_size <= REQ_DIR_SANE_MAX_CU;
        if set_fired {
            unsafe { setter(io20, want_slot, dir_data) };
        }
        // Readback through the (find-or-create) lookup: the dir at entry+0xb0 is a bare
        // stateless-allocator u16string, data union at +0, size at +0x10.
        let coll = if io20 != null {
            unsafe { safe_read_usize(io20) }.unwrap_or(null)
        } else {
            null
        };
        let key = if io20 != null {
            unsafe { safe_read_usize(io20 + 8) }.unwrap_or(0) as i32
        } else {
            0
        };
        let entry = if coll != null && set_fired {
            let lookup: unsafe extern "system" fn(usize, i32) -> usize = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(SAVE_DIR_SLOT_LOOKUP_RVA, "SAVE_DIR_SLOT_LOOKUP_RVA")
                    {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            unsafe { lookup(coll, key) }
        } else {
            null
        };
        let (rb_data, rb_size) = if entry != null {
            let cap = unsafe { safe_read_usize(entry + 0xb0 + 0x18) }.unwrap_or(0);
            let size = unsafe { safe_read_usize(entry + 0xb0 + 0x10) }.unwrap_or(0);
            let data = if cap >= 8 {
                unsafe { safe_read_usize(entry + 0xb0) }.unwrap_or(null)
            } else {
                entry + 0xb0
            };
            (data, size)
        } else {
            (null, 0)
        };
        let rb_text = decode_u16(rb_data, rb_size);
        append_autoload_debug(format_args!(
            "cold-char-mount: SAVE-DIR INSTALL set_fired={set_fired} io20=0x{io20:x} coll=0x{coll:x} key={key} entry=0x{entry:x} readback size={rb_size} text=\"{rb_text}\" (set_fired & readback matches the built path = slot-0 dir installed -> the full read should now find the .sl2 -> b80->3)"
        ));
        // Owner-FSM gate measurement while b80 is still 2. Runtime: reg_count=16 and io18/io20
        // (=owner+0x18/+0x20) stay non-null, so the poll's early-out is not the wall. Inside the FSM
        // tick setter 0x14067a480, with df0==0 it polls the owner FSM (1.16.2 0x140e6e080)(owner):
        // only state-index 0x14 returns 0 (-> b80=3); any index>=2 resets b80=0. The pure getter
        // 0x14240e1a0([owner+0x20]) returns 0x19 when the handle's container ([o20]) is null, else a
        // node index; 0x14 only when idle-ready (container built, current node null, deep gate 0).
        // 2.7.2.0 addresses.
        const STATE_INDEX_GETTER_RVA: usize = 0x240e1a0;
        const OWNER_HANDLE_CONTAINER_OFFSET: usize = 0x0;
        const OWNER_HANDLE_H10_OFFSET: usize = 0x10;
        // `GameMan + 0xdf0` is the length of the `DLString<wchar_t>` inside the `FD4FilePathBase` at
        // `GameMan + 0xdd0` (Ghidra's 1.16.2 `GameMan` type; ctor `lea rdi,[rsi+0xdd0]` at
        // 0x14067644b / 1.17 0x14067729b). The b80 poll (2.7.2.0 `0x14067a480`) gates on
        // `(GLOBAL_GameMan->field479_0xdd0).string.length != 0`, i.e. a save path is set. Decimal.
        const GAME_MAN_FILE_PATH_STRING_LEN_DF0_OFFSET: usize = 0xdf0;
        let owner_fsm =
            er_game_base::mem::read_global_ptr(base, IODEV_GLOBAL_RVA, "IODEV_GLOBAL_RVA");
        let container = if io20 != null {
            unsafe { safe_read_usize(io20 + OWNER_HANDLE_CONTAINER_OFFSET) }.unwrap_or(null)
        } else {
            null
        };
        let h10 = if io20 != null {
            unsafe { safe_read_usize(io20 + OWNER_HANDLE_H10_OFFSET) }.unwrap_or(null)
        } else {
            null
        };
        let h10_deep = if h10 != null {
            unsafe { safe_read_usize(h10 + OWNER_HANDLE_H10_OFFSET) }.unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };
        let fsm_index = if io20 != null {
            let idx_getter: unsafe extern "system" fn(usize) -> i32 = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(STATE_INDEX_GETTER_RVA, "STATE_INDEX_GETTER_RVA") {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            unsafe { idx_getter(io20) }
        } else {
            -1
        };
        let path_len =
            unsafe { *((gm + GAME_MAN_FILE_PATH_STRING_LEN_DF0_OFFSET) as *const usize) };
        let b80_at_init = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        append_autoload_debug(format_args!(
            "cold-char-mount: OWNER-FSM owner=0x{owner_fsm:x} o18=0x{io18:x} o20=0x{io20:x} container=[o20]=0x{container:x} h10=[o20+0x10]=0x{h10:x} h10_deep=[h10+0x10]=0x{h10_deep:x} fsm_index=0x{fsm_index:x} path_len[gm+0xdf0]={path_len} b80={b80_at_init} (idx 0x14=idle->b80=3; 0x19=container-null; path_len!=0=save path set=warm fast-path)"
        ));
        MOUNT_WAITS.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
        MOUNT_PHASE.store(PHASE_POLL, Ordering::SeqCst);
        return;
    }
    if phase == PHASE_LANE {
        // While b80==1, tick the lane driver 0x679510 (IO tick); it resets b80=0 once the preview
        // read completes. Then fire LoadSaveData 0x67b200 to enter the b80=2 lane (populates io18).
        let lane: unsafe extern "system" fn() -> i32 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(B80_LANE1_DRIVER_RVA, "B80_LANE1_DRIVER_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let _ = unsafe { lane() };
        let b80 = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        let w = MOUNT_WAITS.fetch_add(WAIT_INC, Ordering::SeqCst);
        if w % LOG_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS {
            let (io10, io18, io20) = iodev_summary();
            append_autoload_debug(format_args!(
                "cold-char-mount: LANE waits={w} b80={b80} io10=0x{io10:x} io18=0x{io18:x} io20=0x{io20:x}"
            ));
        }
        if b80 == B80_IDLE {
            let loadsave: unsafe extern "system" fn(i32) -> i32 = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(
                        B80_LOAD_SAVE_DATA_INITIATOR_RVA,
                        "B80_LOAD_SAVE_DATA_INITIATOR_RVA",
                    ) {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            let lret = unsafe { loadsave(want_slot) };
            let (io10, io18, io20) = iodev_summary();
            append_autoload_debug(format_args!(
                "cold-char-mount: preview read RESIDENT (b80->0 after {w} lane ticks) -> LoadSaveData 0x{B80_LOAD_SAVE_DATA_INITIATOR_RVA:x} ret={lret} b80={} io10=0x{io10:x} io18=0x{io18:x} io20=0x{io20:x} -> POLL",
                read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET)
            ));
            MOUNT_WAITS.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
            MOUNT_PHASE.store(PHASE_POLL, Ordering::SeqCst);
        } else if w >= MOUNT_POLL_MAX {
            append_autoload_debug(format_args!(
                "cold-char-mount: PREVIEW read never resident after {w} lane ticks (b80 stuck at {b80}, io18 never populated) -- the registered worker is NOT draining the read. TIMEOUT (no-write)"
            ));
            MOUNT_PHASE.store(PHASE_DONE, Ordering::SeqCst);
        }
        return;
    }
    if phase == PHASE_POLL {
        // b80==2 lane: tick the IO lane and poll every frame, as the native_fullread drain does for
        // the 0x280000 full-save buffer. A lane-skip A/B run showed b80 already drops 2->0 in the
        // native frame right after submit: the cold async read completes empty, the worker doing no
        // 0x280000 disk IO.
        let lane: unsafe extern "system" fn() -> i32 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(B80_LANE1_DRIVER_RVA, "B80_LANE1_DRIVER_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let _ = unsafe { lane() };
        let poll: unsafe extern "system" fn(u8, u8) -> i32 = unsafe {
            std::mem::transmute(match crate::gated_game_fn(B80_POLL_RVA, "B80_POLL_RVA") {
                Some(address) => address,
                None => return,
            })
        };
        let _ = unsafe { poll(POLL_ARG, POLL_ARG) };
        let b80 = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        let w = MOUNT_WAITS.fetch_add(WAIT_INC, Ordering::SeqCst);
        // Once b80 bounces to 0: the cold submit 0x67b1a0 only request_transitions state 0xa, so
        // the owner-FSM node parks at idx 0x16 (an async device-read node). The warm Continue step
        // (0x14082ba30) calls 0x67b4e0(cl=0; xor ecx,ecx at 0x14082ba39), whose worker builder
        // 0x140e6ec80 subscribes the node-advance callback to events 0x7..0x12 and submits the save
        // read as an FD4 job-pool job.
        if b80 == B80_IDLE
            && WARM_KICK_FIRED.swap(WAIT_INC, Ordering::SeqCst) == TITLE_OWNER_SCAN_START_ADDRESS
        {
            const NODE_FINALIZER_RVA: usize = er_game_base::rva::SL_RELEASE_REQUEST_RVA;
            // 0x67b4e0 blanks the whole save container (see BLANK_SAVE_CONTAINER_REQUEST_RVA).
            const WARM_LOAD_KICK_RVA: usize = BLANK_SAVE_CONTAINER_REQUEST_RVA;
            // `GameMan + 0xb98` is a `DLDateTime` and 0xba0 its upper half; a second `DLDateTime`
            // follows at 0xba8. The ctor writes both halves through a register:
            //   1406761a3  lea   rbx, [rsi+0xb98]     ; 1.17 0x140676ff3
            //   1406761aa  mov   qword [rbx], r14     ; GameMan+0xb98
            //   1406761ad  and   qword [rbx+8], r12   ; GameMan+0xba0
            //   1406761d7  lea   rbx, [rsi+0xba8]     ; the second DLDateTime
            // so a `this`-relative census misses 0xba0. Ghidra's 1.16.2 `GameMan` type names both
            // `DLDateTime` (ctor pairs 1296/1296, zero moved offsets). Not read here.
            const GAME_MAN_DLDATETIME_B98_OFFSET: usize = 0xb98;
            const GAME_MAN_DLDATETIME_B98_UPPER_BA0_OFFSET: usize = 0xba0;
            // Runtime-proven: the worker builder 0x140e6ec80 returns al=0 unless [owner+0x10]==0
            // (worker) and [owner+0x20]==0 (node); the cold flow built the node first. The finalizer
            // 0x140e6f200 zeroes owner+0x10/+0x18/+0x20 (the idx-0x14 success teardown). owner =
            // iodev = *0x144589390.
            let owner =
                er_game_base::mem::read_global_ptr(base, IODEV_GLOBAL_RVA, "IODEV_GLOBAL_RVA");
            let (o10_pre, o20_pre) = if owner != null {
                unsafe {
                    (
                        safe_read_usize(owner + IODEV_INFLIGHT_10_OFFSET).unwrap_or(null),
                        safe_read_usize(owner + IODEV_REQHANDLE_20_OFFSET).unwrap_or(null),
                    )
                }
            } else {
                (null, null)
            };
            if owner != null {
                let finalizer: unsafe extern "system" fn(usize) = unsafe {
                    std::mem::transmute(
                        match crate::gated_game_fn(NODE_FINALIZER_RVA, "NODE_FINALIZER_RVA") {
                            Some(address) => address,
                            None => return,
                        },
                    )
                };
                unsafe { finalizer(owner) };
            }
            let o20_post = if owner != null {
                unsafe { safe_read_usize(owner + IODEV_REQHANDLE_20_OFFSET) }.unwrap_or(null)
            } else {
                null
            };
            let _ = (
                WARM_LOAD_KICK_RVA,
                GAME_MAN_DLDATETIME_B98_OFFSET,
                GAME_MAN_DLDATETIME_B98_UPPER_BA0_OFFSET,
                o10_pre,
                o20_pre,
                o20_post,
            );
            // The SaveLoad2 load builder (deobf 0x140e6da42) is uncallable in the cold menu-free
            // context: inline on the game task requestLoad (0x14240ac00) deadlocks waiting on async
            // machinery the game task must pump; on a separate thread it crashed (process_exited),
            // with sources validated non-null. So no load call is made.
            append_autoload_debug(format_args!(
                "cold-char-mount: PROPER-LOAD disabled (load builder uncallable cold: inline hangs, off-thread crashes) -- finalize 0x{:x}(owner=0x{owner:x}) done, no load call",
                er_game_base::mem::game_data_addr(base, NODE_FINALIZER_RVA, "NODE_FINALIZER_RVA")
            ));
        }
        if w % LOG_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS {
            let (io10, io18, io20) = iodev_summary();
            // Raw safe reads of the handle's [o20+0] and [[o20+0x10]+0x10]; its type is unknown.
            let (o20_first, h10_deep) = if io20 != null {
                let c0 = unsafe { safe_read_usize(io20) }.unwrap_or(null);
                let h10 = unsafe { safe_read_usize(io20 + 0x10) }.unwrap_or(null);
                let deep = if h10 != null {
                    unsafe { safe_read_usize(h10 + 0x10) }.unwrap_or(usize::MAX)
                } else {
                    usize::MAX
                };
                (c0, deep)
            } else {
                (null, usize::MAX)
            };
            append_autoload_debug(format_args!(
                "cold-char-mount: POLL waits={w} b80={b80} io10=0x{io10:x} io18=0x{io18:x} io20=0x{io20:x} [o20]=0x{o20_first:x} h10_deep=0x{h10_deep:x}"
            ));
        }
        let ac0 = read_i32(FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET);
        let c30 = read_i32(GAME_MAN_SAVED_MAP_C30_OFFSET);
        const C30_ZERO: i32 = 0;
        let (fp_real, fp_level, fp_name_len) = unsafe { char_fingerprint(base) };
        if b80 == B80_IDLE
            && ac0 == want_slot
            && c30 != GAME_MAN_C30_UNSET
            && c30 != C30_ZERO
            && fp_real
        {
            OWN_STEPPER_MOUNT_C30.store(c30, Ordering::SeqCst);
            OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_FIRED_OK, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "cold-char-mount: FULL-LATCH success without b80==3 after {w} polls ac0={ac0} c30=0x{c30:x} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) -- full-read/poll already populated PlayerGameData; NO explicit deserialize needed"
            ));
            unsafe { dump_load_correctness(base, n) };
            MOUNT_PHASE.store(PHASE_DONE, Ordering::SeqCst);
        } else if b80 == B80_RESIDENT {
            append_autoload_debug(format_args!(
                "cold-char-mount: b80 reached RESIDENT(3) after {w} polls -- the registered worker DRAINED the read -> DESERIALIZE"
            ));
            MOUNT_PHASE.store(PHASE_DESER, Ordering::SeqCst);
        } else if w >= MOUNT_POLL_MAX {
            append_autoload_debug(format_args!(
                "cold-char-mount: b80 STUCK at {b80} after {w} polls (worker registered but read never resident) ac0={ac0} c30=0x{c30:x} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) -- TIMEOUT (no-write)"
            ));
            MOUNT_PHASE.store(PHASE_DONE, Ordering::SeqCst);
        }
        return;
    }
    if phase == PHASE_DESER {
        // Before the deserialize, read why c30/char might not apply: the save-path length at
        // GameMan+0xdf0 (non-zero => `0x67b100` takes the fast path and skips the read into
        // 0x67b290's buffer); [mgr+0x18] (the async load job 0x140e6eb80 queued); [0x143d68078]
        // (the c30-write gate on 0x67bd70 inside 0x67b290). Both gates on +0xdf0, `0x140679180` and
        // `0x14067b100`, decompile to `(GLOBAL_GameMan->field479_0xdd0).string.length != 0`.
        const GAME_MAN_FILE_PATH_STRING_LEN_DF0_OFFSET: usize = 0xdf0;
        const ASYNC_JOB_18_OFFSET: usize = 0x18;
        const C30_WRITE_GATE_RVA: usize = er_game_base::rva::SAVE_DATA_SUBSYSTEM_GATE_RVA;
        let path_len =
            unsafe { *((gm + GAME_MAN_FILE_PATH_STRING_LEN_DF0_OFFSET) as *const usize) };
        let job18 = unsafe { *((gm + ASYNC_JOB_18_OFFSET) as *const usize) };
        let c30_gate =
            er_game_base::mem::read_global_ptr(base, C30_WRITE_GATE_RVA, "C30_WRITE_GATE_RVA");
        let deser: unsafe extern "system" fn(i32) -> i32 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let dret = unsafe { deser(want_slot) };
        let c30 = read_i32(GAME_MAN_SAVED_MAP_C30_OFFSET);
        let ac0 = read_i32(FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET);
        append_autoload_debug(format_args!(
            "cold-char-mount: DESERIALIZE slot={want_slot} ret={dret} c30=0x{c30:x} ac0={ac0} | pre-deser path_len(gm+0xdf0)={path_len} async_job(mgr+0x18)=0x{job18:x} c30_gate(0x143d6f108)=0x{c30_gate:x} (path_len!=0 -> 0x67c400 fast-path skips the read = empty parse). NO SetState/NO save write:"
        ));
        unsafe { dump_load_correctness(base, n) };
        // Publish for a delegating STAGE2 caller. ret=0 with PlayerGameData populated occurs for
        // m10_01 saves, so a real character fingerprint also counts as success.
        let (fp_real, fp_level, fp_name_len) = unsafe { char_fingerprint(base) };
        if dret == OWN_STEPPER_DESER_SUCCESS_RET || fp_real {
            OWN_STEPPER_MOUNT_C30.store(c30, Ordering::SeqCst);
            OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_FIRED_OK, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "cold-char-mount: DESER-LATCH success dret={dret} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) c30=0x{c30:x}"
            ));
        } else {
            OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_FIRED_FAIL, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "cold-char-mount: DESER-LATCH fail dret={dret} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) c30=0x{c30:x}"
            ));
        }
        MOUNT_PHASE.store(PHASE_DONE, Ordering::SeqCst);
    }
}
