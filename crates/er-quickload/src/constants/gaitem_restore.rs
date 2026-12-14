// ---- CSGaitemImp pristine-restore before a switch reload ----
// `GLOBAL_CSGaitem` (2.7.2.0 data rva 0x3d70920) is a process-lifetime FD4 singleton, built once
// at boot by the repository-init FUN_140cd6d40 (1.16.2) behind `if (GLOBAL_CSGaitem==0)`. A normal
// quit-to-title releases the player's gaitems via RemoveCSGaitemIns; the return-title chain
// (2.7.2.0 0x67b6a0) skips that, so the next character's deserialize exhausts freeTableIdxQueue
// (head==end -> GetUnindexedGaItemHandle returns 0 -> gaitemInsTable[-1] OOB dispatch, the AV at
// 1.16.2 0x67141a). So at clean title the occupied gaitemInsTable slots are swept through the
// native RemoveCSGaitemIns. See bd system-quit-postswitch-crash-gaitem-freequeue-exhaustion-2026-07-02.
pub(crate) const GLOBAL_CSGAITEM_SINGLETON_RVA: usize = er_game_base::rva::GLOBAL_CSGAITEM_RVA;
/// `CS::GaItemImp::RemoveCSGaitemIns(CSGaitemImp*, uint* gaItemHandle)` -- 2.7.2.0 rva 0x673860.
/// Given a handle it destructs+deallocates gaitemInsTable[index], resets the entry, and pushes
/// index back to freeTableIdxQueue[++end].
pub(crate) const CSGAITEM_REMOVE_INS_RVA: usize = 0x673860;
/// CSGaitemImp field offsets (Ghidra struct, size 0x19038): gaitemInsTable = CSGaitemIns*[0x1400],
/// entries = CSGaitemImpEntry[0x1400] (stride 8: {u32 unindexedGaItemHandle, u32 refCount}),
/// freeTableIdxQueue = uint[0x1400], then head/end ids.
pub(crate) const CSGAITEM_INS_TABLE_OFFSET: usize = 0x8;
pub(crate) const CSGAITEM_ENTRIES_OFFSET: usize = 0xa008;
pub(crate) const CSGAITEM_ENTRY_STRIDE: usize = 0x8;
pub(crate) const CSGAITEM_FREE_QUEUE_HEAD_OFFSET: usize = 0x19008;
pub(crate) const CSGAITEM_FREE_QUEUE_END_OFFSET: usize = 0x1900c;
pub(crate) const CSGAITEM_TABLE_CAPACITY: usize = 0x1400;
/// Count of gaitem ins objects released by the pristine-restore sweep (>0 once per switch reload).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_GAITEM_RESET_RELEASED_COUNT;
/// Count of pristine-restore invocations (should be 1 per switch).
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_GAITEM_RESET_INVOCATIONS;
/// Free-queue slack (0x13ff - free_count) at the last reset, before/after the sweep; healthy is
/// before>0 and after==0.
pub(crate) use er_telemetry_core::counters::SYSTEM_QUIT_GAITEM_RESET_LAST_SLACK_BEFORE;
pub(crate) static SYSTEM_QUIT_GAITEM_RESET_LAST_SLACK_AFTER: AtomicUsize =
    AtomicUsize::new(usize::MAX);
/// The save-data subsystem gate the c30-writer 0x67d070 checks before it writes
/// GameMan+0xc30: `[0x143d6f108]` (2.7.2.0 rva 0x3d6f108). Ghidra names it `GLOBAL_CSEventState`.
///
/// The allocation is `MOV EDX,0x1` / `LEA ECX,[RDX+0x2]` -> `HeapAlloc(size = 3, align = 1)`,
/// consistent with `IsAliveMotion` reading it as `MOVZX EAX, byte [RAX]`. (The 0x270-byte object
/// allocated in the same function is a different global: `MOV [0x143d68448],RAX` on 1.16.2.)
/// World-resource streaming: the block-load request is built from the InGameStep target coord
/// [InGameStep+0x100] and submitted via 0x140aeeff0. The resmgr ([InGameStep+0x250])
/// streaming-enable flag is [resmgr+0xb7c1]; a virtual enabler (1.16.2 0x14066e2e4, not a function
/// start) sets it, builds the session singletons and starts the IO jobs.
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const INGAMESTEP_TARGET_COORD_100_OFFSET: usize = 0x100;
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const INGAMESTEP_RESMGR_250_OFFSET: usize = 0x250;
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const REQUEST_SUBMIT_RVA: usize = 0xaeeff0;
/// `InGameStep::RequestMoveMap` (2.7.2.0 0x140aed590). Builds the world-res loadlist virtual path via
/// `DlFixedString::FormatV` -- but only when its `param_2` target BlockId (`*rdx`) is valid
/// (`!= -1` and `IsNonDebugArea(area) == area < 0x59`). With an invalid BlockId the loadlist path
/// stays empty, `STEP_MoveMap_LoadlistInit` builds nothing, the dest `WorldBlockRes` is never
/// created and `STEP_WorldResWait` (mms_step 3) stalls forever. When armed by our own load and
/// `*param_2` is invalid, the hook substitutes the deserialized saved-map BlockId from
/// GameMan+0xc30 so the native chain runs. RE: bd
/// render-handoff-freeze-worldreswait-loadlist-root-2026-07-18.
pub(crate) const REQUEST_MOVE_MAP_RVA: usize = 0xaed590;
/// Area-id ceiling of `IsNonDebugArea` (2.7.2.0 0x140721510 == `areaId < 0x59`). A BlockId whose area
/// byte `((blockid >> 24) & 0xff)` is >= this is a debug area for which RequestMoveMap skips FormatV.
pub(crate) const REQUEST_MOVE_MAP_NONDEBUG_AREA_CEIL: u32 = 0x59;
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SESSION_SINGLETON_A_RVA: usize = TitleSessionRva::SessionA as usize;
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SESSION_SINGLETON_B_RVA: usize = TitleSessionRva::SessionB as usize;
/// The streaming-enable receiver is resmgr = deref(deref(MoveMapStep+0xf0)+0x10), vtable
/// 0x142a831a0 (2.7.2.0; InGameStep+0x250 is the WorldRes owner, a different object). It needs the
/// streaming/session driver singleton 0x143d83118 (2.7.2.0; the job machine asserts if null),
/// built by the lazy getter (1.16.2 0x140cd6c50).
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const RESMGR_EXPECTED_VTABLE_RVA: usize = 0x2a831a0;
/// World-stream worker build+register: IngameInit's SetState tail 0x140b0c550 (2.7.2.0), whose
/// `[this+0x48] >= 7` arm constructs the world-stream worker (ctor 1.16.2 0x141eceb10) and
/// registers it with the FD4 scheduler (key 0x59682f01 via 1.16.2 0x142656b00). The arm uses only
/// globals/stack after the +0x48 check, so a synthetic `this` (zeroed, +0x48=7) suffices.
pub(crate) const WORLD_WORKER_BUILD_RVA: usize = 0xb0c550;
pub(crate) const SYNTHETIC_STEP_THIS_SIZE: usize = 0x60;
pub(crate) const SYNTHETIC_STEP_STATE_OFFSET: usize = 0x48;
pub(crate) const WORLD_WORKER_BUILD_STATE: i32 = 7;
/// 1.16.2 0x4842d40 is fromsoftware-rs's `runtime_heap_allocator` (the `DLAllocator` singleton):
/// 4057 RIP-relative refs and the cached-singleton getter at 1.16.2 0x140078ed5. Built at startup
/// and always non-null, so it says nothing about a stream task (bd
/// `rva-4842d40-is-heap-allocator-not-stream-task`).
pub(crate) fn runtime_heap_allocator_ptr_or_null() -> usize {
    DLAllocator::runtime_heap_allocator() as *const DLAllocator as usize
}
/// World/scene singletons built by MoveMapStep::STEP_MsbLoad (1.16.2 0x140af8f00). Non-null
/// == MsbLoad ran.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const WORLD_SINGLETON_A_RVA: usize = er_game_base::rva::FIELD_AREA_PTR_RVA;
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const WORLD_SINGLETON_B_RVA: usize = er_game_base::rva::CS_WORLD_GEOM_MAN_GLOBAL_RVA;
pub(crate) use er_title_flow::MOVEMAPSTEP_WORLDRES_F0_OFFSET;
pub(crate) use er_title_flow::WORLDRES_RESMGR_10_OFFSET;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const DIAG_NULL_CHAIN: i32 = -2;
/// The block coord/map-id the MoveMapStep requests in STEP_WorldResWait: at
/// [[MoveMapStep+0xf0]+0x2c] (2.7.2.0 0x140625ed0 reads byte3 as the target area); 0 means the
/// saved world position never loaded.
pub(crate) const WORLDRES_COORD_2C_OFFSET: usize = 0x2c;
/// Resource-manager block array scan (mirrors 1.16.2 0x14066d3e0): entries at
/// [resmgr+0xb3030 + i*8]; each entry's block area = [[entry+0x8]+0xc].
pub(crate) const WORLDRES_BLOCK_ARRAY_B3030_OFFSET: usize = 0xb3030;
pub(crate) const BLOCK_ENTRY_AREAOBJ_8_OFFSET: usize = 0x8;
pub(crate) const BLOCK_AREAOBJ_AREA_C_OFFSET: usize = 0xc;
/// Recurring-observer names for the same layout: it scans resmgr + RESMGR_BLOCK_ARRAY_B3030_OFFSET,
/// stride 8, reading areaId = *(*(block + BLOCK_INNER_8_OFFSET) + BLOCK_AREA_C_OFFSET) as u8
/// (pure reads).
pub(crate) const RESMGR_BLOCK_ARRAY_B3030_OFFSET: usize = WORLDRES_BLOCK_ARRAY_B3030_OFFSET;
pub(crate) const BLOCK_INNER_8_OFFSET: usize = BLOCK_ENTRY_AREAOBJ_8_OFFSET;
pub(crate) const BLOCK_AREA_C_OFFSET: usize = BLOCK_AREAOBJ_AREA_C_OFFSET;
/// Target areaId from the requested block coord (wrm+0x2c / req_coord):
/// (block_coord >> SHIFT) & MASK (0x1c000000 -> 0x1c).
pub(crate) const TARGET_AREA_FROM_COORD_SHIFT: u32 = 24;
pub(crate) const TARGET_AREA_FROM_COORD_MASK: u32 = 0xff;
/// Cap the recurring observer's block-array scan at min(block_count, this) for safety.
pub(crate) const OBSERVER_BLOCK_SCAN_CAP: i64 = 64;
/// How many distinct areaIds the observer collects for the log line.
pub(crate) const OBSERVER_AREAID_SAMPLE_MAX: usize = 8;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const TARGET_AREA_M10: i32 = 0x0a;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const BLOCK_SCAN_MAX: i32 = 64;
pub(crate) const BLOCK_ENTRY_STRIDE: usize = 8;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const BLOCK_SAMPLE_COUNT: usize = 4;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const BLOCK_AREA_BYTE_MASK: u32 = 0xff;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const BLOCK_SAMPLE_SHIFT: u32 = 8;
/// Poison `~MsbFileCap` writes over `msbResCap` after releasing it.
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const MSB_FILECAP_DESTROYED_SENTINEL: usize = 0xdead_beef;

/// `FD4::FD4FileCap::AddDefaultFileLoadProcess`, 2.7.2.0 VA 0x14265cc10:
/// `bool AddDefaultFileLoadProcess(FD4FileCap* cap /*rcx*/, FD4FileLoadProcess* loadProcess /*rdx*/)`.
/// Builds the FD4FileLoadProcessor and self-enqueues IO to the live FD4 workers (RequestDCX ->
/// RSResourceFileRequest -> GLOBAL_LoadManager). World-asset file loads only; no save IO.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const ADD_DEFAULT_FILE_LOAD_PROCESS_RVA: usize = 0x265cc10;
/// FD4FileCap layout (len 0x90, Ghidra dump): `FD4FileLoadProcess*` at +0x78; `loadState` at +0x88
/// (4 = already resident).
pub(crate) const FILECAP_LOAD_PROCESS_78_OFFSET: usize = 0x78;
pub(crate) const FILECAP_LOADSTATE_88_OFFSET: usize = 0x88;
/// `loadState` sentinel meaning the FD4FileCap finished loading (already resident -> do not dispatch).
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const FILECAP_LOADSTATE_COMPLETE: i32 = 4;
/// WorldBlockRes holds the m28 area's FD4FileCap(s): the primary at +0x40 and an optional second at
/// +0x48 (the IsNonDebugArea branch; m28/0x1c populates both, and phase-2 gates on both).
pub(crate) const WORLDBLOCKRES_FILECAP_40_OFFSET: usize = 0x40;
pub(crate) const WORLDBLOCKRES_FILECAP2_48_OFFSET: usize = 0x48;
/// The resmgr 0xb3030 array entry `block` is a container (WorldBlockData): the WorldBlockRes elements
/// live in an inline array at `*(block+0xce0)`, count `*(block+0xcd8)` (i32), stride 0xb98 -- decoded
/// from the keyed getter vt+0x8 (2.7.2.0 0x140630770): `movslq 0xcd8(rcx); mov 0xce0(rcx),r11;
/// elem=r11+i*0xb98`. Each element is a WorldBlockRes (phase byte +0x35, caps +0x40/+0x48). Read
/// directly: the getter needs a `key` in rdx.
pub(crate) const WORLDBLOCK_CONTAINER_COUNT_CD8_OFFSET: usize = 0xcd8;
pub(crate) const WORLDBLOCK_CONTAINER_ARRAY_CE0_OFFSET: usize = 0xce0;
pub(crate) const WORLDBLOCKRES_ELEM_STRIDE_B98: usize = 0xb98;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const DIAG_PHASE_NONE: i32 = -1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const DIAG_COUNT_ZERO: i32 = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const DIAG_COUNT_ONE: i32 = 1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const DIAG_SAMPLE_ZERO: u32 = 0;
/// Global holding the GameMan pointer (`mov rax,[rip]` in set_save_slot 0x67bb10 (2.7.2.0)
/// / save_slot_get (1.16.2 0x678ca0)). Read-only diagnostics of the PlayGame load-pair
/// preconditions read GameMan through this.
pub(crate) fn game_man_ptr_or_null() -> usize {
    GameMan::instance_ptr().map_or(NULL_MODULE_BASE, |ptr| ptr as usize)
}
pub(crate) use er_title_flow::FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET;
pub(crate) use er_title_flow::GAME_MAN_SAVE_STATE_B80_OFFSET;
/// GameDataMan, the "slot manager" the save-snapshot probe reads. The native save-mgr update
/// (1.16.2 0x14067f5d0) arms autoload (GameMan+0xb72=1) only when its gates pass, one of which is
/// the slot-record container [slotmgr+0x8].
pub(crate) fn game_data_man_ptr_or_null() -> usize {
    GameDataMan::instance_ptr().map_or(NULL_MODULE_BASE, |ptr| ptr as usize)
}
/// The SimpleTitleStep step-fn table (2.7.2.0 base abs 0x143d78610, owner+0x10) is in writable
/// .data. idx10 = STEP_MenuJobWait = base + 10*0x10 = abs 0x143d786b0 (RVA 0x3d786b0), dispatched
/// every frame at the press-any-button title; patching it runs our handler in-context
/// (rcx=owner, rdx=FD4Time).
pub(crate) const TITLE_STEP_IDX10_SLOT_RVA: usize = 0x3d786b0;
/// Native Continue/Load confirm handler (reads owner=[rcx+8]; slot-select + child
/// request + SetState(5)). Invoked via a {[+8]=owner} shim. 2.7.2.0 rva.
pub(crate) const CONTINUE_CONFIRM_RVA: usize = 0xb0fd50;
/// Continue/Load manager object global (2.7.2.0 .data abs 0x143d64fb8; ==0 at rest in the deobf
/// image, built at runtime). `[mgr]` = the manager vtable, `[mgr + 8]` = the recipe's
/// literal "owner" used by the native-fullread commit recipe (read-only, for the own-load owner
/// diagnostic; continue_confirm takes the SetState-able title owner instead). It is `GameDataMan`
/// (1.16.2 Ghidra: 734 xrefs, readers `AddInventoryEquip` / `Deserialize` / `CanBeVisitor`).
pub(crate) const CONTINUE_MANAGER_GLOBAL_RVA: usize = er_game_base::rva::GAME_DATA_MAN_GLOBAL_RVA;

/// LoadGame-job build factory (2.7.2.0 `FUN_1408279b0`). Builds
/// the LoadGame `CS::MenuJobWithContext<LoadJobContext>` via the menu-heap factory and returns it in
/// `*out` with refcount 1. Win64 fastcall `(out: *DLRefCountPtr<MenuJob>, ctx_parent, save_slot:i32,
/// owner_ctx)`. Only `out` (our local) and `save_slot` (the int slot) are required by the deser/map
/// self-build path; `ctx_parent`/`owner_ctx` are the outer profile-selection UI context (stored as
/// lambda captures, every build-path deref null-guarded) -- passed as 0 here (see `own_load_install_job`).
pub(crate) const LOADGAME_JOB_BUILD_RVA: usize = 0x8279b0;
/// `DLUT::DLReferenceCountPointer<MenuJob>` ASSIGN/INSTALL helper (2.7.2.0 `FUN_1407aa890`). Win64 fastcall
/// `(slot: *MenuJob*, src: *MenuJob* (longlong*))`: writes `*slot = *src`, `AtomicIncrement`s the new
/// occupant, then `AtomicDecrement`s/releases the prior occupant and zeroes `*src` (move-assign).
/// Installs the built job into `owner+0x130`, releasing the idle `IfElseJob` it replaces.
pub(crate) const MENUJOB_ASSIGN_RVA: usize = 0x7aa890;
/// MenuJobQueue field offsets (for diagnostics): the queued-job ring count at +0x178 grows by 1 on a
/// successful PushBackJob; the active job stays at +0x130.
pub(crate) const MENUJOB_QUEUE_COUNT_178_OFFSET: usize = 0x178;
/// The MenuJob slot `CS::TitleStep::STEP_MenuJobWait` ticks every frame via
/// `ExecuteMenuJob((MenuJob**)&owner->field85_0x130, &time)`. Installing the LoadGame job here makes
/// the per-frame title step drive it (self-build -> deser -> world stream). Owner-relative byte offset.
pub(crate) const TITLE_OWNER_MENUJOB_SLOT_130_OFFSET: usize = 0x130;
/// LoadGame `MenuJobWithContext<LoadJobContext>` vtable (2.7.2.0 VA `0x142acc350`, at the
/// `0x140000000` image base). Logged after install, never used as a gate.
pub(crate) const MENUJOB_LOADGAME_VTABLE_VA: usize =
    0x1_4000_0000 + ProfileLoadMenuRva::MenuJobLoadContextVtable as usize;
/// Idle title `CS::MenuJobSequence::IfElseJob` vtable (2.7.2.0 VA `0x142aa7ac8`) that occupies
/// `owner+0x130` before install. Logged only.
pub(crate) const MENUJOB_IFELSE_VTABLE_VA: usize = 0x142aa7ac8;
/// MenuJob `+0x68` built-flag byte (0 before first Run tick, 1 after self-build) and `+0x70` inner
/// FixOrderJobSequence ptr (0 -> built). Dumped before/after install.
pub(crate) const MENUJOB_BUILT_FLAG_68_OFFSET: usize = 0x68;
pub(crate) const MENUJOB_INNER_SEQ_70_OFFSET: usize = 0x70;
/// `CS::FixOrderJobSequence::currentJobIndex` (`+0x10`) on the IfElseJob/inner seq -- advances as the
/// job sequence steps. Dumped before/after install.
pub(crate) const MENUJOB_CURRENT_JOB_INDEX_10_OFFSET: usize = 0x10;

