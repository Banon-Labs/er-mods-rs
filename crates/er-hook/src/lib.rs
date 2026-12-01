//! Shared MinHook FFI wrapper and the cross-DLL hook union.
//!
//! The `MH_*` externs, `MH_STATUS`, the `MhHook` wrapper and the hook union live here so every game
//! cdylib shares one copy and MinHook's C source is compiled once (build.rs). The `no_mangle`
//! registrar exports are opt-in per cdylib through [`export_union_registrar!`].
// PARITY: names, casing and declared-but-uncalled items follow MinHook's C header; a per-item
// allow would annotate nearly every line of a binding file.
#![allow(dead_code, non_snake_case, non_camel_case_types, missing_docs)]

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Whether an absolute address is a sound place to write into the running image, asked of that
/// image's own function table (`.pdata`). Runtime-derived addresses use this instead of the
/// constant detour allowlist.
mod detour_site;

// Logging seam: this crate logs through a function pointer the host DLL installs with
// `set_hook_logger` (er-quickload does it in DllMain, before any hook is registered). With none
// installed, logging is a no-op.
/// Signature of a logging sink: the union/registry code hands it `format_args!` output.
pub type HookLogFn = fn(std::fmt::Arguments<'_>);
static HOOK_LOGGER: AtomicUsize = AtomicUsize::new(0);

/// Install the sink for union/registry log lines. Call once, before any hook registration.
///
/// Also installs it as `er-game-base`'s address-resolution logger. Each cdylib links its own copy
/// of both crates, so an uninstalled sink is silent per DLL, and `MH_ERROR_UNSUPPORTED_FUNCTION`
/// means either MinHook's own refusal or the build gate's: only the logged line says which.
pub fn set_hook_logger(logger: HookLogFn) {
    HOOK_LOGGER.store(logger as usize, Ordering::Release);
    er_game_base::game_build::set_address_logger(logger);
}

pub(crate) fn hook_log(args: std::fmt::Arguments<'_>) {
    let raw = HOOK_LOGGER.load(Ordering::Acquire);
    if raw != 0 {
        // SAFETY: `raw` is only ever a `HookLogFn` stored by `set_hook_logger`.
        let logger: HookLogFn = unsafe { std::mem::transmute::<usize, HookLogFn>(raw) };
        logger(args);
    }
}

// Hook union. MinHook binds one detour per address, so two features hooking one game function
// silently drop one. The first registrant on an address installs a dispatcher from a fixed pool
// (no runtime codegen) that owns the real trampoline; each handler's `orig` slot points at the next
// handler, and the last one's at the game trampoline, so no handler is dropped.
//
// Handlers are integer/pointer only. An integer dispatcher forwards no `xmm` register, so a
// float-argument target gets whatever the caller left in `xmm1`; `dlstring_lookat_math.rs`,
// `er-npc-possess/src/hud/detour.rs`, `er-invasion-warp/src/announce.rs` and
// `install_title_update_hook` stay on a bare `MhHook` for that reason.
//
// # A handler takes exactly the dispatcher's arity
//
// Chaining stores the new handler into the previous handler's `orig` slot, so a handler that calls
// its orig through the game's narrower signature leaves `r8`/`r9` unset for the next handler, or
// drops a return value the game uses. A game function that takes fewer arguments is unharmed: the
// extra registers are the caller's own, forwarded verbatim. `scripts/check-union-hook-abi.py`
// enforces this.
//
// # Five and seven arguments get their own pools
//
// In the Microsoft x64 convention the fifth argument is the stack slot at `[rsp+0x20]`; a
// four-argument dispatcher never writes it, so a five-argument callee reads whatever the caller left
// above its home area. For `AddCancelButton` (`system_quit_duplicate_add_cancel_button_hook`) that
// argument is a function pointer the game calls. Same failure class as the world block ctor at
// `0x62ec00`, runtime-proven 2026-07-17 in `menu_trace_hooks.rs`: stack args lost by a
// four-register hook, access violation. [`UnionFn5`] and [`UnionFn7`] have separate dispatcher
// pools so the four-argument handlers compile untouched.
//
// One address is one arity. All pools index the same slot table, and [`union_admission`] refuses a
// registration at a second arity before MinHook is touched: a second `MH_CreateHook` would return
// `MH_ERROR_ALREADY_CREATED` and one arity's handlers would never run.
pub type UnionFn = unsafe extern "system" fn(usize, usize, usize, usize) -> usize;
/// The five-argument shape, for a target whose fifth integer/pointer argument arrives at
/// `[rsp+0x20]`. Same chaining contract as [`UnionFn`]: what a handler finds in its `orig` slot
/// may be the next handler rather than the game trampoline, so it must call through this
/// signature and not through the game's own narrower one.
pub type UnionFn5 = unsafe extern "system" fn(usize, usize, usize, usize, usize) -> usize;
/// The seven-argument shape: arguments five to seven arrive at `[rsp+0x20]`, `[rsp+0x28]` and
/// `[rsp+0x30]`. For `CS::CanUseGoods(goodsId, PlayerIns*, SpecialEffect*, CharacterType,
/// rightWeaponId, leftWeaponId, cannotConsumeForRepair)`. Same chaining contract as [`UnionFn`].
pub type UnionFn7 =
    unsafe extern "system" fn(usize, usize, usize, usize, usize, usize, usize) -> usize;

/// How many arguments a union slot's dispatcher forwards. It picks the dispatcher pool, and two
/// registrations on one address may not disagree about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnionArity {
    Four,
    Five,
    Seven,
}

impl UnionArity {
    /// The pooled dispatcher for `slot` at this arity. Both pools are `MAX_UNION_SLOTS` long and
    /// share the slot index space, so one slot is one address at one arity.
    fn dispatcher(self, slot: usize) -> *mut c_void {
        match self {
            UnionArity::Four => DISPATCHERS[slot] as *mut c_void,
            UnionArity::Five => DISPATCHERS5[slot] as *mut c_void,
            UnionArity::Seven => DISPATCHERS7[slot] as *mut c_void,
        }
    }

    fn label(self) -> &'static str {
        match self {
            UnionArity::Four => "4-argument",
            UnionArity::Five => "5-argument",
            UnionArity::Seven => "7-argument",
        }
    }
}
// One slot per unique game address (chained handlers share one). Sized for this DLL's targets
// plus a companion's: er-reload-trace routes its ~40 load/menu hooks through the hub's union.
const MAX_UNION_SLOTS: usize = 96;

struct UnionEntry {
    /// The address the first registrant named. It is `target` unless that registrant asked for a
    /// jump at the entry to be followed, in which case the detour sits on the code the jump lands
    /// on and this keeps the entry the later registrants will name.
    entry: usize,
    /// Where the dispatcher's detour is written.
    target: usize,
    trampoline: usize,
    /// Which dispatcher pool holds this slot, and therefore how many arguments every handler on
    /// this address is called with. A registration at the other arity is refused.
    arity: UnionArity,
    /// handler fn ptr + its caller-owned `orig` slot, in chain order.
    handlers: Vec<(usize, &'static AtomicUsize)>,
}

impl UnionEntry {
    /// Does a registration naming `address` belong to this slot? Either address does: the entry a
    /// registrant names, or the place the detour went.
    fn claims(&self, address: usize) -> bool {
        self.entry == address || self.target == address
    }
}

static UNIONS: Mutex<Vec<UnionEntry>> = Mutex::new(Vec::new());
/// Lock-free head-handler per slot, read on every dispatch (no mutex in the hot path).
#[allow(clippy::declare_interior_mutable_const)]
static UNION_HEADS: [AtomicUsize; MAX_UNION_SLOTS] =
    [const { AtomicUsize::new(0) }; MAX_UNION_SLOTS];

unsafe extern "system" fn union_dispatch<const N: usize>(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let head = UNION_HEADS[N].load(Ordering::Acquire);
    if head == 0 {
        return 0;
    }
    let f: UnionFn = unsafe { std::mem::transmute::<usize, UnionFn>(head) };
    unsafe { f(a, b, c, d) }
}

/// [`union_dispatch`] that also forwards the fifth argument at `[rsp+0x20]`.
unsafe extern "system" fn union_dispatch5<const N: usize>(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
) -> usize {
    let head = UNION_HEADS[N].load(Ordering::Acquire);
    if head == 0 {
        return 0;
    }
    let f: UnionFn5 = unsafe { std::mem::transmute::<usize, UnionFn5>(head) };
    unsafe { f(a, b, c, d, e) }
}

/// [`union_dispatch`] that also forwards the three stack arguments above the home area.
unsafe extern "system" fn union_dispatch7<const N: usize>(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
    g: usize,
) -> usize {
    let head = UNION_HEADS[N].load(Ordering::Acquire);
    if head == 0 {
        return 0;
    }
    let handler: UnionFn7 = unsafe { std::mem::transmute::<usize, UnionFn7>(head) };
    unsafe { handler(a, b, c, d, e, f, g) }
}

/// Every dispatcher pool from one slot list, so they cannot come out different lengths and a slot
/// index cannot mean one thing in one pool and another in the other.
macro_rules! union_dispatcher_pools {
    ($($n:literal)*) => {
        static DISPATCHERS: [UnionFn; MAX_UNION_SLOTS] =
            [ $( union_dispatch::<$n> as UnionFn ),* ];
        static DISPATCHERS5: [UnionFn5; MAX_UNION_SLOTS] =
            [ $( union_dispatch5::<$n> as UnionFn5 ),* ];
        static DISPATCHERS7: [UnionFn7; MAX_UNION_SLOTS] =
            [ $( union_dispatch7::<$n> as UnionFn7 ),* ];
    };
}
union_dispatcher_pools!(
    0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23
    24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47
    48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63 64 65 66 67 68 69 70 71
    72 73 74 75 76 77 78 79 80 81 82 83 84 85 86 87 88 89 90 91 92 93 94 95
);

/// What a registration means for the union table, decided before MinHook is touched. Pure, so the
/// rule (the arity refusal in particular) is testable on the host, which has no `MH_CreateHook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnionAdmission {
    /// Nothing owns this address yet: this registrant installs the dispatcher in this slot.
    Create(usize),
    /// This address is already union-owned at the same arity; chain onto the entry at this index.
    Chain(usize),
    /// This exact handler is already on this address -- an install that ran twice. Nothing to do.
    AlreadyPresent,
    /// This address is union-owned at the other arity. Two dispatchers on one prologue means one
    /// arity's handlers never run, so the newcomer is refused instead.
    ArityConflict(UnionArity),
    /// Every slot in the pool is taken.
    Exhausted,
}

/// Classify a registration against the union table.
fn union_admission(
    unions: &[UnionEntry],
    target: usize,
    handler_addr: usize,
    arity: UnionArity,
) -> UnionAdmission {
    if let Some((index, entry)) = unions
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.claims(target))
    {
        if entry.arity != arity {
            return UnionAdmission::ArityConflict(entry.arity);
        }
        // A duplicate registration of the same handler is an idempotent retry, not a second
        // handler: appending it would chain the handler to itself and spin on the first dispatch.
        if entry.handlers.iter().any(|(h, _)| *h == handler_addr) {
            return UnionAdmission::AlreadyPresent;
        }
        return UnionAdmission::Chain(index);
    }
    let slot = unions.len();
    if slot >= MAX_UNION_SLOTS {
        return UnionAdmission::Exhausted;
    }
    UnionAdmission::Create(slot)
}

/// [`union_admission`] for a registrant that names a function entry and lets `locate` say where the
/// detour is written. Returns the admission and that address, or `None` when `locate` refuses.
///
/// The table is asked before `locate` runs. Once this image has detoured an entry, the entry opens
/// with this image's own `jmp rel32`, and a jump-following locator would follow it to this image's
/// relay and claim a second slot there. The caller holds the table lock across both, so nothing can
/// detour the entry in between.
fn located_admission(
    unions: &[UnionEntry],
    entry: usize,
    locate: &dyn Fn(usize) -> Option<usize>,
    handler_addr: usize,
    arity: UnionArity,
) -> Option<(UnionAdmission, usize)> {
    if let Some(owner) = unions.iter().find(|slot| slot.claims(entry)) {
        return Some((
            union_admission(unions, entry, handler_addr, arity),
            owner.target,
        ));
    }
    let target = locate(entry)?;
    Some((union_admission(unions, target, handler_addr, arity), target))
}

/// Append `handler_addr` to `entry`'s chain: the previous last handler's `orig` now calls it, and
/// its own `orig` calls the game trampoline. Returns the new chain length. Every registrant takes
/// the same two stores, so the chain nests with the first registrant outermost.
fn chain_append(
    entry: &mut UnionEntry,
    handler_addr: usize,
    orig_slot: &'static AtomicUsize,
) -> usize {
    if let Some((_, prev_orig)) = entry.handlers.last() {
        prev_orig.store(handler_addr, Ordering::Release); // prev -> new
    }
    orig_slot.store(entry.trampoline, Ordering::Release); // new -> game orig
    entry.handlers.push((handler_addr, orig_slot));
    entry.handlers.len()
}

/// Register `handler` on `target`, chaining through `orig_slot`. First registrant installs
/// the dispatcher + owns the trampoline; later ones append and no handler is ever dropped.
///
/// # Safety
/// `handler` must be a valid `UnionFn` matching the target's ABI; `orig_slot` must be the
/// static the handler reads to call its original.
pub unsafe fn register_union_hook(
    target: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    // Checked first: `target` is the union's key, and a refused address must never become one.
    let target = match resolve_target(target, &format!("register_union_hook 0x{target:x}")) {
        Some(resolved) => resolved,
        None => return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION),
    };
    unsafe { register_union_hook_resolved(target, handler, orig_slot) }
}

/// [`register_union_hook`] for an address derived from the running image (an AOB hit in `.text`,
/// a function pointer read from a live vtable), which has no detour allowlist row.
///
/// Instead of the allowlist, `detour_site::write_site_is_sound` asks the running image's `.pdata`
/// whether this is a function entry (or an unwind-less leaf) with room for MinHook's five bytes,
/// and refuses an address inside another function's body.
///
/// # Safety
/// Same contract as [`register_union_hook`], plus: `target` must have been derived from the
/// running image. A constant passed here skips the allowlist, its only check, undetected.
pub unsafe fn register_union_hook_runtime_derived(
    target: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    #[cfg(windows)]
    {
        let what = format!("register_union_hook_runtime_derived 0x{target:x}");
        if !detour_site::write_site_is_sound(target, detour_site::DETOUR_PATCH_BYTES, &what) {
            return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION);
        }
    }
    unsafe { register_union_hook_resolved(target, handler, orig_slot) }
}

/// Register a four-argument handler on a game function entry, following an Arxan stub if the
/// running process has left one there.
///
/// An Arxan-stubbed entry opens `jmp rel32`; MinHook would write its five bytes over the jump and
/// the detour would catch nothing while reporting itself installed. The jump is followed inside
/// the registration, under the table lock and the process-wide hook lock, and only when no slot in
/// this image already owns `entry`, so this image's own detour is never read back as a stub (see
/// [`located_admission`]).
///
/// This registers on this image's own union. An entry several DLLs hook belongs on
/// [`register_shared_hook_following_arxan`].
///
/// # Safety
/// Same contract as [`register_union_hook_runtime_derived`]: `handler` must be a valid [`UnionFn`]
/// matching the target's ABI, `orig_slot` must be the static the handler reads to call its
/// original through [`UnionFn`] (it may be the next handler in the chain rather than the game
/// trampoline), and `entry` must have been derived from the running image.
#[cfg(windows)]
pub unsafe fn register_union_hook_runtime_derived_following_arxan(
    entry: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    let what = format!("register_union_hook_runtime_derived_following_arxan 0x{entry:x}");
    let locate = |address: usize| detour_target_following_arxan(address, &what);
    unsafe {
        register_union_hook_located(
            entry,
            &locate,
            handler as usize,
            orig_slot,
            UnionArity::Four,
        )
    }
}

/// Register a seven-argument handler on a game function entry, following an Arxan stub if the
/// running process has left one there. The only public seven-argument entry point: a wrong arity
/// and an unfollowed stub both fail silently.
///
/// # Safety
/// `handler` must be a valid [`UnionFn7`] matching the target's ABI (exactly seven
/// integer/pointer arguments, no floats); `orig_slot` must be the static the handler reads to call
/// its original, and the handler must call that value through [`UnionFn7`] rather than through the
/// game's own signature, because it may be the next handler in the chain. `entry` must have been
/// derived from the running image.
#[cfg(windows)]
pub unsafe fn register_union_hook7_runtime_derived(
    entry: usize,
    handler: UnionFn7,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    let what = format!("register_union_hook7_runtime_derived 0x{entry:x}");
    let locate = |address: usize| detour_target_following_arxan(address, &what);
    unsafe {
        register_union_hook_located(
            entry,
            &locate,
            handler as usize,
            orig_slot,
            UnionArity::Seven,
        )
    }
}

/// Where a detour on `entry` must be written on the running build, Arxan included.
///
/// * The entry holds the image's own code: it is audited against the image's function table and
///   returned.
/// * The entry opens with Arxan's `jmp rel32`: the body it lands on is returned. That body is
///   outside the image, so `.pdata` cannot audit it; the entry is still a declared function entry,
///   and the jump says where its code went.
///
/// `None` when the entry is not a sound detour site.
#[cfg(windows)]
pub fn detour_target_following_arxan(entry: usize, what: &str) -> Option<usize> {
    if let Some(body) = detour_site::follow_arxan_stub(entry) {
        let mut opening = [0u8; 1];
        if !unsafe { er_game_base::mem::read_bytes(body, &mut opening) } {
            hook_log(format_args!(
                "SITE REFUSED ({what}): 0x{entry:x} is an Arxan stub to 0x{body:x}, which cannot be \
                 read"
            ));
            return None;
        }
        return Some(body);
    }
    detour_site::write_site_is_sound(entry, detour_site::DETOUR_PATCH_BYTES, what).then_some(entry)
}

/// [`register_union_hook`] for a target whose fifth integer/pointer argument arrives at
/// `[rsp+0x20]`. Same chain and slot table; only the dispatcher differs.
///
/// # Safety
/// `handler` must be a valid [`UnionFn5`] matching the target's ABI (exactly five
/// integer/pointer arguments, no floats); `orig_slot` must be the static the handler reads to
/// call its original, and the handler must call that value through [`UnionFn5`] rather than
/// through the game's own signature, because it may be the next handler in the chain.
pub unsafe fn register_union_hook5(
    target: usize,
    handler: UnionFn5,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    let target = match resolve_target(target, &format!("register_union_hook5 0x{target:x}")) {
        Some(resolved) => resolved,
        None => return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION),
    };
    unsafe { register_union_hook5_resolved(target, handler, orig_slot) }
}

/// [`register_union_hook5`] for an address derived from the running image; see
/// [`register_union_hook_runtime_derived`].
///
/// # Safety
/// Same contract as [`register_union_hook5`], plus: `target` must have been derived from the
/// running image. Passing a constant here is a bug this cannot detect.
pub unsafe fn register_union_hook5_runtime_derived(
    target: usize,
    handler: UnionFn5,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    #[cfg(windows)]
    {
        let what = format!("register_union_hook5_runtime_derived 0x{target:x}");
        if !detour_site::write_site_is_sound(target, detour_site::DETOUR_PATCH_BYTES, &what) {
            return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION);
        }
    }
    unsafe { register_union_hook5_resolved(target, handler, orig_slot) }
}

/// [`register_union_hook`] on an address already checked for the running build. One check per
/// target is the contract.
///
/// Private on purpose. An address is correct for the running build for one of two reasons, and
/// each owes a different check:
///
/// * [`register_union_hook`] checked a 2.7.2.0 constant against the build and the detour
///   allowlist;
/// * [`register_union_hook_runtime_derived`] took the address from the running image and audits it
///   against that image's function table.
///
/// A `pub` unchecked entry point would be a third way that skips both and looks like them at a
/// call site.
///
/// # Safety
/// Same contract as [`register_union_hook`], plus: `target` must already be correct for the
/// running build.
///
/// Not `#[cfg(windows)]`, because its caller `register_union_hook` is not either.
unsafe fn register_union_hook_resolved(
    target: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    unsafe {
        register_union_hook_resolved_with(target, handler as usize, orig_slot, UnionArity::Four)
    }
}

/// [`register_union_hook_resolved`] for a [`UnionFn5`] handler.
///
/// # Safety
/// Same contract as [`register_union_hook_resolved`], with `handler` a [`UnionFn5`] and `target` a
/// five-argument function.
unsafe fn register_union_hook5_resolved(
    target: usize,
    handler: UnionFn5,
    orig_slot: &'static AtomicUsize,
) -> Result<(), MH_STATUS> {
    unsafe {
        register_union_hook_resolved_with(target, handler as usize, orig_slot, UnionArity::Five)
    }
}

/// The registration body every arity shares, with `handler` erased to its address so the store
/// orderings, failure rollback and log lines are one code path.
///
/// # Safety
/// `handler_addr` must be a live function of exactly `arity` arguments matching the target's ABI,
/// `orig_slot` must be the static that handler reads to call its original, and `target` must
/// already be correct for the running build.
unsafe fn register_union_hook_resolved_with(
    target: usize,
    handler_addr: usize,
    orig_slot: &'static AtomicUsize,
    arity: UnionArity,
) -> Result<(), MH_STATUS> {
    let as_given = |address: usize| Some(address);
    unsafe { register_union_hook_located(target, &as_given, handler_addr, orig_slot, arity) }
}

/// The registration body every union entry point shares: `entry` is the address the caller named,
/// and `locate` says where on the running image the detour for it is written.
///
/// # Reading the prologue and patching it is one step across every image
///
/// `MH_CreateHook` copies the target's opening instructions into the trampoline, and
/// `MH_EnableHook` later writes `jmp rel32` over them without rereading
/// (`vendor/minhook/src/hook.c`, `EnableHookLL`). Every DLL links its own MinHook and installs from
/// its own boot thread, so two images could both copy a pristine prologue; the second write
/// replaces the first, and the first image's handlers never run while its log says `hook ok`.
/// Measured 2026-10-22, profile `all-mods-enabled.me3`, cursor predicate `0x140766b00`:
/// er-duel-rules, er-cel-shade and er-invasion-warp each logged `SITE OK` and `hook ok`, the live
/// entry jumped to er-invasion-warp's relay (trampoline holding the game's `48 89 5c 24 10`), and
/// er-duel-rules' handler counted zero calls over 82 menu frames.
///
/// So the process-wide hook lock is held from before `locate` reads the entry until the detour is
/// enabled. A second image then reads the first image's jump, MinHook stacks onto it, and both
/// detours run.
///
/// # Safety
/// `handler_addr` must be a live function of exactly `arity` arguments matching the target's ABI,
/// `orig_slot` must be the static that handler reads to call its original, and `locate` must answer
/// an address that is correct for the running build.
unsafe fn register_union_hook_located(
    entry: usize,
    locate: &dyn Fn(usize) -> Option<usize>,
    handler_addr: usize,
    orig_slot: &'static AtomicUsize,
    arity: UnionArity,
) -> Result<(), MH_STATUS> {
    // Attempt and outcome are separate lines: MinHook accepting an address does not mean the detour
    // fires (a stale-build address installs fine and fires zero times).
    hook_log(format_args!(
        "hook attempt: {} wants game addr 0x{entry:x} ({})",
        as_dll_off(handler_addr),
        arity.label()
    ));
    // Taken before the table lock and before anything reads the entry, and released after the
    // enable below. `MH_EnableHook` takes it again on this thread, which a Win32 mutex allows.
    let _registration = freeze_guard::hold("union registration");
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        s => {
            hook_failed(entry, handler_addr, s, "MinHook could not initialise");
            return Err(s);
        }
    }
    let mut unions = UNIONS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((admission, target)) = located_admission(&unions, entry, locate, handler_addr, arity)
    else {
        // `locate` has logged which check refused the entry.
        return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION);
    };
    let slot = match admission {
        UnionAdmission::AlreadyPresent => return Ok(()),
        UnionAdmission::Exhausted => return Err(MH_STATUS::MH_ERROR_MEMORY_ALLOC),
        UnionAdmission::ArityConflict(existing) => {
            // Refused before any MinHook call, so the incumbent keeps working.
            hook_log(format_args!(
                "HOOK UNION ARITY CONFLICT: game addr 0x{target:x} is union-owned as {}, so the \
                 {} registration by {} is refused -- one prologue holds one dispatcher, and \
                 installing a second would leave one arity's handlers unreachable with nothing \
                 logged. One of the two has the target's signature wrong.",
                existing.label(),
                arity.label(),
                as_dll_off(handler_addr)
            ));
            // Also logged as a registry collision. Not `MH_OK`, so no owner row is pushed.
            registry_record(
                target,
                handler_addr,
                MH_STATUS::MH_ERROR_ALREADY_CREATED,
                HookOwner::Union,
            );
            return Err(MH_STATUS::MH_ERROR_ALREADY_CREATED);
        }
        UnionAdmission::Chain(index) => {
            let chained = chain_append(&mut unions[index], handler_addr, orig_slot);
            // Recorded so a later bare `MhHook` collision names every chained handler.
            registry_note_union_chain(target, handler_addr);
            hook_log(format_args!(
                "HOOK UNION: game addr 0x{target:x} now chains {chained} handlers (added {}, {})",
                as_dll_off(handler_addr),
                arity.label()
            ));
            return Ok(());
        }
        UnionAdmission::Create(slot) => slot,
    };
    let mut trampoline = null_mut();
    let create_status = unsafe {
        MH_CreateHook(
            target as *mut c_void,
            arity.dispatcher(slot),
            &mut trampoline,
        )
    };
    // Recorded as the handler, not the pool dispatcher, whose offset means nothing to a reader.
    // When a bare detour already holds this prologue, this is the line naming the union as loser.
    registry_record(target, handler_addr, create_status, HookOwner::Union);
    if create_status != MH_STATUS::MH_OK {
        hook_failed(
            target,
            handler_addr,
            create_status,
            "MinHook refused to create the detour",
        );
    }
    create_status.ok()?;
    // Arm the slot before enabling: `union_dispatch` returns 0 for a null head without calling the
    // game, which on the Scaleform file-open wrapper (hot throughout boot) hands the engine a NULL
    // File*. The dispatcher is unreachable until enabled, so publishing first is free.
    UNION_HEADS[slot].store(handler_addr, Ordering::Release);
    let mut owned = UnionEntry {
        entry,
        target,
        trampoline: trampoline as usize,
        arity,
        handlers: Vec::new(),
    };
    chain_append(&mut owned, handler_addr, orig_slot); // sole handler -> game orig
    match unsafe { MH_EnableHook(target as *mut c_void) } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ENABLED => {}
        s => {
            // Nothing is patched, so leave no armed head behind for a later slot reuse to inherit.
            UNION_HEADS[slot].store(0, Ordering::Release);
            orig_slot.store(0, Ordering::Release);
            hook_failed(
                target,
                handler_addr,
                s,
                "MinHook could not enable the detour",
            );
            return Err(s);
        }
    }
    unions.push(owned);
    if target == entry {
        hook_log(format_args!(
            "hook ok: {} now owns game addr 0x{target:x} ({}) -- the detour is installed and \
             enabled",
            as_dll_off(handler_addr),
            arity.label()
        ));
    } else {
        hook_log(format_args!(
            "hook ok: {} now owns 0x{target:x}, where the jump at game addr 0x{entry:x} lands \
             ({}) -- the detour is installed and enabled",
            as_dll_off(handler_addr),
            arity.label()
        ));
    }
    Ok(())
}

/// The failure half of the attempt/outcome pair, naming the likely cause. A build mismatch is
/// refused earlier (`resolve_target`), so it is not offered for a collision.
fn hook_failed(target: usize, handler_addr: usize, status: MH_STATUS, what: &str) {
    let likely = match status {
        MH_STATUS::MH_ERROR_ALREADY_CREATED => {
            "another detour in this DLL's MinHook instance already owns this address; register \
             both handlers through the union instead"
        }
        _ => {
            "the address may not be a function entry on the running build; re-measure it on \
             eldenring-deobf-1.17.2.bin before trusting it"
        }
    };
    hook_log(format_args!(
        "hook failed: {} could not take game addr 0x{target:x} -- {what} ({status:?}). Likely \
         cause: {likely}.",
        as_dll_off(handler_addr)
    ));
}

// Cross-DLL union. `register_union_hook` unions handlers within one DLL only: its table, pool and
// MinHook instance are statics, which are per DLL. Two DLLs detouring one prologue get two
// instances; the second `MH_CreateHook` returns `MH_ERROR_ALREADY_CREATED` and the loser reports
// installed but never runs. Measured 2026-08-23: `er-quickload` and `er-armament-icons` both
// detoured `TITLE_SCALEFORM_FILE_OPEN_RVA`; in an eleven-native profile the product reported
// `file_open_observer_installed = true` with `file_open_hits = 0` for a whole session, against 113
// hits loaded alone.
//
// A hub DLL publishes its union as the `er_effects_union_register_2720` export.
// [`register_shared_hook`] registers through the hub when one is loaded and through this DLL's own
// union otherwise. The hub is elected from the exports ([`elect_union_host`]).

/// C-ABI shape of the product DLL's `er_effects_union_register_2720` export
/// (`crates/er-quickload/src/mh.rs`): `(target, handler, *mut orig_slot) -> 0 ok | -1 null slot |
/// positive `MH_STATUS` on MinHook failure`.
pub type UnionRegisterFn = unsafe extern "system" fn(usize, UnionFn, *mut usize) -> i32;

/// C-ABI shape of the `er_effects_union_register5_2720` export: the same contract with a
/// [`UnionFn5`] handler.
///
/// # Arity is in the export name, not an argument
///
/// Companions resolve exports by string, and users install DLLs one at a time from separate
/// releases, so a new companion meets older hubs. An older hub would decode an arity argument as a
/// [`UnionFn`] registration: a four-argument dispatcher calling a handler whose fifth argument is
/// never written (for `AddCancelButton`, a function pointer the game calls), with no log line. A
/// distinct name is a null `GetProcAddress` on an older hub, and the caller takes the logged local
/// fallback.
pub type UnionRegister5Fn = unsafe extern "system" fn(usize, UnionFn5, *mut usize) -> i32;

/// Which MinHook instance a [`register_shared_hook`] call ended up on. Worth logging: it is the
/// difference between "chained onto the product's detour" and "installed a second instance that
/// may be about to lose a trampoline race".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookRoute {
    /// Chained into another image's union: another loaded module is the hub. Named from when the
    /// hub was always `er_quickload.dll`.
    ProductUnion,
    /// This DLL's own union -- no other module exports a registrar, or this DLL is the hub.
    LocalUnion,
}

/// The product DLL's base name. Probed before the election, so companions built before the
/// election existed keep working beside a newer product.
#[cfg(windows)]
const PRODUCT_DLL_NAME: &[u8] = b"er_quickload.dll\0";
// This name is an ABI: companions resolve it by string, so it keeps the `er_effects_` prefix. The
// `_2720` suffix marks the addresses as native 2.7.2.0 rvas. An older companion passes a 1.16.2
// rva and expects translation; where that equals another function's 2.7.2.0 rva (`0x67a810` is
// one), a native hub would chain it onto the wrong prologue. The new name makes that a null
// `GetProcAddress` and a logged local fallback.
#[cfg(windows)]
const UNION_REGISTER_EXPORT: &[u8] = b"er_effects_union_register_2720\0";
/// The five-argument sibling of [`UNION_REGISTER_EXPORT`], versioned for the same reason.
#[cfg(windows)]
const UNION_REGISTER5_EXPORT: &[u8] = b"er_effects_union_register5_2720\0";
/// The export that takes a runtime-derived function entry and follows a jump at it in the hub. Its
/// own name for the reason [`UnionRegister5Fn`] has one: an older hub lacks it, which is a null
/// `GetProcAddress` and a logged fallback.
///
/// The cursor predicate at 2.7.2.0 `0x766b00` may open with Arxan's `jmp rel32`. Without this
/// export every DLL answering it hooked it on its own MinHook instance, which lost three handlers
/// of four on 2026-10-22 (see `register_union_hook_located`).
#[cfg(windows)]
const UNION_REGISTER_FOLLOWING_ARXAN_EXPORT: &[u8] =
    b"er_effects_union_register_following_arxan_2720\0";

/// Define the C-ABI registrar exports that make the calling cdylib a hook union hub: four
/// arguments, five arguments, and four arguments on a runtime-derived entry whose jump is followed
/// in the hub.
///
/// A macro, not functions here: an `unsafe(no_mangle)` definition in an rlib is re-exported by
/// every cdylib that links it, so every companion would advertise itself as a hub. Invoke it only
/// from a deliberate hub -- today `er-quickload` and `er-quit-menu`. The second exists because a
/// profile without the product had no hub, so every companion fell to `HookRoute::LocalUnion`, a
/// private MinHook instance each.
///
/// The expansion carries no `cfg`: the caller applies it, because a host build has no `MH_*`
/// symbols and a retained `no_mangle` body would pull them in.
///
/// # Safety
///
/// The exports it defines carry the contracts on [`register_union_hook`] and
/// [`register_union_hook5`]: `handler` must match `target`'s ABI at the arity its export names,
/// `target` must be a real code address in this process, and `orig_slot_ptr` must point at a live,
/// aligned `usize` cell that outlives every dispatch -- a companion `'static`.
#[macro_export]
macro_rules! export_union_registrar {
    () => {
        /// C-ABI export: hand a companion's detour to this image's MinHook instance.
        ///
        /// `orig_slot_ptr` points at a `usize` cell in the companion's image; the union stores the
        /// trampoline, or the next chained handler, there. The companion stays loaded for the
        /// process lifetime, so treating it as `'static` is sound. Returns `0` on success, `-1` for
        /// a null `orig_slot_ptr`, or the `MH_STATUS` code as a positive `i32`.
        ///
        /// # Safety
        /// See `er_hook::export_union_registrar`.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn er_effects_union_register_2720(
            target: usize,
            handler: $crate::UnionFn,
            orig_slot_ptr: *mut usize,
        ) -> i32 {
            if orig_slot_ptr.is_null() {
                return -1;
            }
            // AtomicUsize is a repr(transparent) wrapper over usize, so a *mut usize aliases it
            // soundly.
            let orig_slot: &'static ::core::sync::atomic::AtomicUsize =
                unsafe { &*(orig_slot_ptr as *const ::core::sync::atomic::AtomicUsize) };
            match unsafe { $crate::register_union_hook(target, handler, orig_slot) } {
                Ok(()) => 0,
                Err(status) => status as i32,
            }
        }

        /// C-ABI export: the five-argument sibling of `er_effects_union_register_2720`, a separate
        /// name for the reason on `er_hook::UnionRegister5Fn`.
        ///
        /// # Safety
        /// See `er_hook::export_union_registrar`.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn er_effects_union_register5_2720(
            target: usize,
            handler: $crate::UnionFn5,
            orig_slot_ptr: *mut usize,
        ) -> i32 {
            if orig_slot_ptr.is_null() {
                return -1;
            }
            let orig_slot: &'static ::core::sync::atomic::AtomicUsize =
                unsafe { &*(orig_slot_ptr as *const ::core::sync::atomic::AtomicUsize) };
            match unsafe { $crate::register_union_hook5(target, handler, orig_slot) } {
                Ok(()) => 0,
                Err(status) => status as i32,
            }
        }

        /// C-ABI export: `er_effects_union_register_2720` for a game function entry the companion
        /// read out of the running image, with a jump at the entry followed here, in the hub.
        ///
        /// `entry` is an absolute address on the running image, not an rva. The hub audits it
        /// against the running image's own function table and follows a jump at it under its table
        /// lock, so the hub's own detour on the entry is never read back as a jump to follow.
        ///
        /// # Safety
        /// See `er_hook::export_union_registrar`, and
        /// `er_hook::register_union_hook_runtime_derived_following_arxan`: `entry` must have been
        /// derived from the running image.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn er_effects_union_register_following_arxan_2720(
            entry: usize,
            handler: $crate::UnionFn,
            orig_slot_ptr: *mut usize,
        ) -> i32 {
            if orig_slot_ptr.is_null() {
                return -1;
            }
            let orig_slot: &'static ::core::sync::atomic::AtomicUsize =
                unsafe { &*(orig_slot_ptr as *const ::core::sync::atomic::AtomicUsize) };
            match unsafe {
                $crate::register_union_hook_runtime_derived_following_arxan(
                    entry, handler, orig_slot,
                )
            } {
                Ok(()) => 0,
                Err(status) => status as i32,
            }
        }
    };
}

/// Default poll budget for [`register_shared_hook`]: ~1s at 25ms. me3 loads natives in profile
/// order, so a companion's install thread can run before the hub's `LoadLibrary` and would take
/// the local union. Natives load within milliseconds of each other, and the fallback is correct
/// behavior, so overshooting costs only a late arm.
#[cfg(windows)]
const PRODUCT_RESOLVE_TRIES: u32 = 40;
#[cfg(windows)]
const PRODUCT_RESOLVE_SLEEP_MS: u32 = 25;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn Sleep(ms: u32);
}

// Electing the hub. Every loaded module is asked for the registrar export, and among those that
// answer the lowest load base wins (the rule of `er_quit_menu_core::row_registry::elect`). Every
// image walks the same loader list and reaches the same winner, so no shared state, named kernel
// object or load-order convention is needed. Asking by file name is not enough: a second exporter
// with the product absent left each DLL on its own MinHook instance.
//
// A module list is a snapshot, so two hub-capable shells arriving on either side of one poll could
// each conclude it has the lowest base. The retry budget (a second, against natives mapped within
// milliseconds) keeps that theoretical, and is why the election runs inside the poll loop.

/// One module the election considers: its load base, and whether it exports the registrar. Split
/// out so [`elect_union_host`] is a pure function testable on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnionCandidate {
    /// The module's load base, as the loader reports it.
    pub base: usize,
    /// Whether this module answers `GetProcAddress` for the registrar being resolved. Each arity is
    /// elected on its own export, so a hub that predates `er_effects_union_register5_2720` is not a
    /// candidate for the five-argument path.
    pub exports_registrar: bool,
}

/// Which module owns the process's union for one registrar, from the candidate list alone.
///
/// `Some(base)`: register through that image. `None`: this image owns the address, because nothing
/// exports the registrar or because this image is the elected hub.
///
/// Self-exclusion is the `winner != self_base` clause, not a filter over the input. Dropping this
/// image from the candidates would make the lowest-based hub elect the second-lowest while that one
/// elected it back: two MinHook instances on one prologue.
pub fn elect_union_host(candidates: &[UnionCandidate], self_base: usize) -> Option<usize> {
    let winner = candidates
        .iter()
        .filter(|candidate| candidate.exports_registrar)
        .map(|candidate| candidate.base)
        .min()?;
    (winner != self_base).then_some(winner)
}

/// Module bases from the PEB loader's in-memory-order list (also used by
/// `er_quit_menu_core::row_registry`). `EnumProcessModules` would need another `windows` feature
/// and psapi; the PEB list is what it reads anyway, and Wine implements it faithfully.
///
/// A `Local\` file mapping does not work as the shared record under Proton: it produced a separate
/// section per caller (run br-20260913-140957-b22b, both DLLs claimed the row table at
/// `0x4fca0000` and `0x4f520000`).
#[cfg(windows)]
pub fn loaded_module_bases() -> Vec<usize> {
    #[repr(C)]
    struct ListEntry {
        flink: *mut ListEntry,
        blink: *mut ListEntry,
    }

    // `InMemoryOrderLinks` sits at +0x10 of `LDR_DATA_TABLE_ENTRY`, and `DllBase` at +0x30, so from
    // a list entry the base is at +0x20.
    const DLL_BASE_FROM_IN_MEMORY_ORDER_LINK: usize = 0x20;
    const PEB_LDR_OFFSET: usize = 0x18;
    const LDR_IN_MEMORY_ORDER_LIST_OFFSET: usize = 0x20;

    let mut bases = Vec::new();
    unsafe {
        let peb: usize;
        std::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, preserves_flags));
        if peb == 0 {
            return bases;
        }
        let ldr = *((peb + PEB_LDR_OFFSET) as *const usize);
        if ldr == 0 {
            return bases;
        }
        let head = (ldr + LDR_IN_MEMORY_ORDER_LIST_OFFSET) as *mut ListEntry;
        let mut cursor = (*head).flink;
        // Bounded: a corrupted list must not spin the boot thread forever.
        for _ in 0..512 {
            if cursor.is_null() || cursor == head {
                break;
            }
            let base = *((cursor as usize + DLL_BASE_FROM_IN_MEMORY_ORDER_LINK) as *const usize);
            if base != 0 {
                bases.push(base);
            }
            cursor = (*cursor).flink;
        }
    }
    bases
}

/// Host builds have no loader list; tests exercise the election over hand-written lists.
#[cfg(not(windows))]
pub fn loaded_module_bases() -> Vec<usize> {
    Vec::new()
}

/// Every loaded module, paired with whether it exports `name`.
#[cfg(windows)]
fn union_candidates(name: &[u8]) -> Vec<UnionCandidate> {
    loaded_module_bases()
        .into_iter()
        .map(|base| UnionCandidate {
            base,
            // A module handle is its load base on Windows, so the walk's output is already what
            // `GetProcAddress` wants.
            exports_registrar: !unsafe { GetProcAddress(base as *mut c_void, name.as_ptr()) }
                .is_null(),
        })
        .collect()
}

/// What the named `er_quickload.dll` probe settled, before the election is consulted.
#[cfg(windows)]
enum NamedProbe {
    /// `er_quickload.dll` is mapped, is not this image, and exports this registrar.
    Hub(*mut c_void),
    /// `er_quickload.dll` is this image, so it owns the address locally. Decisive: were the
    /// product to run the election, it could elect another hub whose named probe points back at
    /// the product, and each would file handlers in the other's table.
    ThisImage,
    /// No `er_quickload.dll`, or one without this arity's export (an older product beside a newer
    /// shell). Both fall to the election.
    Elsewhere,
}

/// Ask the loader for `er_quickload.dll` by name and see how far that alone gets.
#[cfg(windows)]
fn probe_named_product(name: &[u8]) -> NamedProbe {
    let hmod = unsafe { GetModuleHandleA(PRODUCT_DLL_NAME.as_ptr()) };
    if hmod.is_null() {
        return NamedProbe::Elsewhere;
    }
    // Our own export would round-trip through the C ABI back into the local union.
    if hmod as usize == dll_base() {
        return NamedProbe::ThisImage;
    }
    let proc = unsafe { GetProcAddress(hmod, name.as_ptr()) };
    if proc.is_null() {
        NamedProbe::Elsewhere
    } else {
        NamedProbe::Hub(proc)
    }
}

/// Resolve the elected hub's `er_effects_union_register_2720` export, polling `tries` times at
/// `sleep_ms` intervals. `None`: no other module exports it, or this DLL is the hub; either way the
/// caller owns the address. The name predates the election; `er-reload-trace` calls it.
///
/// Pass `tries = 1, sleep_ms = 0` for a non-blocking probe.
#[cfg(windows)]
pub fn resolve_product_union_register(tries: u32, sleep_ms: u32) -> Option<UnionRegisterFn> {
    let proc = resolve_union_register_export(UNION_REGISTER_EXPORT, tries, sleep_ms)?;
    // SAFETY: the export's C-ABI shape is fixed by the product DLL, and both images stay mapped
    // for the process lifetime, so the pointer stays valid.
    Some(unsafe { std::mem::transmute::<*mut c_void, UnionRegisterFn>(proc) })
}

/// [`resolve_product_union_register`] for the five-argument export. `None` also covers a hub that
/// predates it. The election runs over this export, so an older `er_quickload.dll` does not shadow
/// a hub that carries it.
#[cfg(windows)]
pub fn resolve_product_union_register5(tries: u32, sleep_ms: u32) -> Option<UnionRegister5Fn> {
    let proc = resolve_union_register_export(UNION_REGISTER5_EXPORT, tries, sleep_ms)?;
    // SAFETY: as above, for the five-argument shape.
    Some(unsafe { std::mem::transmute::<*mut c_void, UnionRegister5Fn>(proc) })
}

/// The polling resolve every registrar shares: the named product first, then the election.
///
/// Only "nothing exports this registrar yet" (the load-order race) waits for another attempt;
/// every other outcome is final, so a hub that elects itself returns at once.
#[cfg(windows)]
fn resolve_union_register_export(name: &[u8], tries: u32, sleep_ms: u32) -> Option<*mut c_void> {
    for attempt in 0..tries.max(1) {
        match probe_named_product(name) {
            NamedProbe::Hub(proc) => return Some(proc),
            NamedProbe::ThisImage => return None,
            NamedProbe::Elsewhere => {}
        }
        let candidates = union_candidates(name);
        match elect_union_host(&candidates, dll_base()) {
            Some(base) => {
                let proc = unsafe { GetProcAddress(base as *mut c_void, name.as_ptr()) };
                if !proc.is_null() {
                    return Some(proc);
                }
            }
            // `None` with an exporter present means this image won, so there is nothing to wait
            // for; `None` with no exporter at all means the hub may still be loading.
            None if candidates.iter().any(|c| c.exports_registrar) => return None,
            None => {}
        }
        if attempt + 1 < tries.max(1) && sleep_ms > 0 {
            unsafe { Sleep(sleep_ms) };
        }
    }
    None
}

/// Register `handler` on `target` through whichever union owns the process's MinHook instance for
/// it: the elected hub's when another module exports a registrar, this DLL's own otherwise.
///
/// Use this, never a bare [`MhHook`], for any prologue a second ME3 DLL might also detour.
/// `scripts/check-shared-hook-rvas.py` finds those addresses; `scripts/me3-dll-conflicts.toml`
/// records each one.
///
/// # Safety
/// `handler` must be a valid [`UnionFn`] matching `target`'s ABI (<=4 integer/pointer args), and
/// `orig_slot` must be the `'static` cell it reads to call its original. That cell may hold the
/// next handler in the chain, so the handler must call it through [`UnionFn`], not the game's
/// narrower signature.
#[cfg(windows)]
pub unsafe fn register_shared_hook(
    target: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
) -> Result<HookRoute, MH_STATUS> {
    // Unresolved: [`register_shared_hook_with_budget`] resolves once, after the branch, in the
    // image that owns the detour.
    unsafe {
        register_shared_hook_with_budget(
            target,
            handler,
            orig_slot,
            PRODUCT_RESOLVE_TRIES,
            PRODUCT_RESOLVE_SLEEP_MS,
        )
    }
}

/// [`register_shared_hook`] with an explicit resolve budget.
///
/// Pass `tries = 1, sleep_ms = 0` from a game-frame caller: every native is loaded long before
/// `CSTaskImp` exists, so one probe is the answer, and polling would stall the game thread when no
/// hub is present. The budget also keeps two hub-capable shells from each deciding, on either side
/// of one poll, that it holds the lowest base (see [`elect_union_host`]).
///
/// # One resolve, after the branch
///
/// `target` arrives unresolved and each branch resolves it once, in the image that owns the detour
/// (the hub's export calls [`register_union_hook`]). Resolving before the branch made the hub
/// resolve a second time, which under the old 1.16.2 -> 1.17 translation table re-translated an
/// address that was also another row's source (er-reload-trace `native_submit`: `0x7ac890 ->
/// 0x7ad710 -> 0x7ae590`).
///
/// # Safety
/// Same contract as [`register_shared_hook`].
#[cfg(windows)]
pub unsafe fn register_shared_hook_with_budget(
    target: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
    tries: u32,
    sleep_ms: u32,
) -> Result<HookRoute, MH_STATUS> {
    if let Some(register) = resolve_product_union_register(tries, sleep_ms) {
        hook_log(format_args!(
            "HOOK SHARED (0x{target:x}): handing the UNRESOLVED address to the elected hub's \
             union, which owns the single resolve for this branch"
        ));
        // AtomicUsize is a repr(transparent) usize, so handing the hub a `*mut usize` into our
        // own static is sound; our image outlives every dispatch.
        let slot_ptr = orig_slot.as_ptr();
        return match unsafe { register(target, handler, slot_ptr) } {
            0 => Ok(HookRoute::ProductUnion),
            // -1 is the export's null-slot rejection, which cannot happen here (the pointer comes
            // from a live static) -- reported as unknown rather than silently mapped to a status.
            code if code < 0 => Err(MH_STATUS::MH_UNKNOWN),
            code => Err(mh_status_from_i32(code)),
        };
    }
    // No other hub, so this image owns the one resolve.
    let target = match resolve_target(
        target,
        &format!("register_shared_hook_with_budget 0x{target:x}"),
    ) {
        Some(resolved) => resolved,
        None => return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION),
    };
    unsafe { register_union_hook_resolved(target, handler, orig_slot) }
        .map(|()| HookRoute::LocalUnion)
}

/// [`register_shared_hook`] for a [`UnionFn5`] handler.
///
/// # Safety
/// Same contract as [`register_union_hook5`], and the same note about the `orig` slot: what it
/// holds may be the next handler in the chain, so the handler must call it through [`UnionFn5`].
#[cfg(windows)]
pub unsafe fn register_shared_hook5(
    target: usize,
    handler: UnionFn5,
    orig_slot: &'static AtomicUsize,
) -> Result<HookRoute, MH_STATUS> {
    unsafe {
        register_shared_hook5_with_budget(
            target,
            handler,
            orig_slot,
            PRODUCT_RESOLVE_TRIES,
            PRODUCT_RESOLVE_SLEEP_MS,
        )
    }
}

/// [`register_shared_hook5`] with an explicit resolve budget; one resolve, after the branch, as in
/// [`register_shared_hook_with_budget`].
///
/// A hub without `er_effects_union_register5_2720` sends this down the local branch, which is two
/// MinHook instances on one prologue if the hub also detours it, so that case logs its own line.
///
/// # Safety
/// Same contract as [`register_shared_hook5`].
#[cfg(windows)]
pub unsafe fn register_shared_hook5_with_budget(
    target: usize,
    handler: UnionFn5,
    orig_slot: &'static AtomicUsize,
    tries: u32,
    sleep_ms: u32,
) -> Result<HookRoute, MH_STATUS> {
    if let Some(register) = resolve_product_union_register5(tries, sleep_ms) {
        hook_log(format_args!(
            "HOOK SHARED 5-ARG (0x{target:x}): handing the UNRESOLVED address to the elected \
             hub's union, which owns the single resolve for this branch"
        ));
        // Sound for the reason in `register_shared_hook_with_budget`.
        let slot_ptr = orig_slot.as_ptr();
        return match unsafe { register(target, handler, slot_ptr) } {
            0 => Ok(HookRoute::ProductUnion),
            code if code < 0 => Err(MH_STATUS::MH_UNKNOWN),
            code => Err(mh_status_from_i32(code)),
        };
    }
    if resolve_product_union_register(1, 0).is_some() {
        // A hub with the four-argument export but not this one predates this path.
        hook_log(format_args!(
            "HOOK SHARED 5-ARG (0x{target:x}): a union hub is loaded but exports no \
             er_effects_union_register5_2720, so this handler takes its own MinHook instance -- if the \
             hub also detours this prologue the two instances will corrupt each other's \
             trampolines. Rebuild the hub DLL from the same tree as this shell."
        ));
    }
    // No other hub, so this image owns the one resolve.
    let target = match resolve_target(
        target,
        &format!("register_shared_hook5_with_budget 0x{target:x}"),
    ) {
        Some(resolved) => resolved,
        None => return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION),
    };
    unsafe { register_union_hook5_resolved(target, handler, orig_slot) }
        .map(|()| HookRoute::LocalUnion)
}

/// [`register_union_hook_runtime_derived_following_arxan`] through the elected hub's union, for an
/// entry several DLLs detour: one MinHook instance owns it, and the hub follows a jump at it. With
/// no other hub, it registers on this image's own union.
///
/// # Safety
/// Same contract as [`register_union_hook_runtime_derived_following_arxan`]: `handler` must be a
/// valid [`UnionFn`] matching the target's ABI and must call its `orig` slot through [`UnionFn`],
/// because the slot may hold the next handler in the chain, and `entry` must have been derived
/// from the running image.
#[cfg(windows)]
pub unsafe fn register_shared_hook_following_arxan(
    entry: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
) -> Result<HookRoute, MH_STATUS> {
    unsafe {
        register_shared_hook_following_arxan_with_budget(
            entry,
            handler,
            orig_slot,
            PRODUCT_RESOLVE_TRIES,
            PRODUCT_RESOLVE_SLEEP_MS,
        )
    }
}

/// [`register_shared_hook_following_arxan`] with an explicit resolve budget; see
/// [`register_shared_hook_with_budget`] for when one probe is right.
///
/// A hub without `er_effects_union_register_following_arxan_2720` sends this down the local
/// branch, with its own log line. The two instances do not overwrite each other (every union
/// registration holds the process-wide hook lock from its read to its enable), but the handlers
/// sit in two stacked chains instead of one table.
///
/// # Safety
/// Same contract as [`register_shared_hook_following_arxan`].
#[cfg(windows)]
pub unsafe fn register_shared_hook_following_arxan_with_budget(
    entry: usize,
    handler: UnionFn,
    orig_slot: &'static AtomicUsize,
    tries: u32,
    sleep_ms: u32,
) -> Result<HookRoute, MH_STATUS> {
    if let Some(proc) =
        resolve_union_register_export(UNION_REGISTER_FOLLOWING_ARXAN_EXPORT, tries, sleep_ms)
    {
        // SAFETY: the export's C-ABI shape is fixed by `export_union_registrar!`, and both images
        // stay mapped for the process lifetime.
        let register = unsafe { std::mem::transmute::<*mut c_void, UnionRegisterFn>(proc) };
        hook_log(format_args!(
            "HOOK SHARED ENTRY (0x{entry:x}): handing the runtime-derived entry to the elected \
             hub's union, which follows a jump at it and owns the one detour"
        ));
        // Sound for the reason in `register_shared_hook_with_budget`.
        let slot_ptr = orig_slot.as_ptr();
        return match unsafe { register(entry, handler, slot_ptr) } {
            0 => Ok(HookRoute::ProductUnion),
            code if code < 0 => Err(MH_STATUS::MH_UNKNOWN),
            code => Err(mh_status_from_i32(code)),
        };
    }
    if resolve_product_union_register(1, 0).is_some() {
        hook_log(format_args!(
            "HOOK SHARED ENTRY (0x{entry:x}): a union hub is loaded but exports no \
             er_effects_union_register_following_arxan_2720, so this handler takes this image's own \
             MinHook instance. Rebuild the hub DLL from the same tree as this shell."
        ));
    }
    unsafe { register_union_hook_runtime_derived_following_arxan(entry, handler, orig_slot) }
        .map(|()| HookRoute::LocalUnion)
}

/// Reconstruct an [`MH_STATUS`] from the `i32` the cross-DLL export returns.
fn mh_status_from_i32(code: i32) -> MH_STATUS {
    match code {
        0 => MH_STATUS::MH_OK,
        1 => MH_STATUS::MH_ERROR_ALREADY_INITIALIZED,
        2 => MH_STATUS::MH_ERROR_NOT_INITIALIZED,
        3 => MH_STATUS::MH_ERROR_ALREADY_CREATED,
        4 => MH_STATUS::MH_ERROR_NOT_CREATED,
        5 => MH_STATUS::MH_ERROR_ENABLED,
        6 => MH_STATUS::MH_ERROR_DISABLED,
        7 => MH_STATUS::MH_ERROR_NOT_EXECUTABLE,
        8 => MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION,
        9 => MH_STATUS::MH_ERROR_MEMORY_ALLOC,
        10 => MH_STATUS::MH_ERROR_MEMORY_PROTECT,
        11 => MH_STATUS::MH_ERROR_MODULE_NOT_FOUND,
        12 => MH_STATUS::MH_ERROR_FUNCTION_NOT_FOUND,
        _ => MH_STATUS::MH_UNKNOWN,
    }
}

/// Central hook registry: every MinHook detour creation records its target here. A second
/// `MH_CreateHook` on an address returns `MH_ERROR_ALREADY_CREATED` and the loser never runs; which
/// one wins depends on thread install order (non-deterministic on native Windows, consistent under
/// Wine), so the registry logs the collision at install time, naming the offset and both detours.
///
/// Rows carry [`HookOwner`], so a collision says whether the incumbent is a bare detour (a real
/// contest) or the union (the newcomer should register through it). Union hooks are recorded too:
/// without them, run `br-20260831-160354-2513` (1.17.0) reported `already hooked by detour(s) []`
/// when two save-safety guards bare-hooked `0x14067c050` / `0x14067c0e0`, which the union already
/// owned for the menu trace's observers.
static HOOK_REGISTRY: Mutex<Vec<HookRegistration>> = Mutex::new(Vec::new());

/// One recorded registration: which game address, whose detour, and by which installer.
struct HookRegistration {
    target: usize,
    detour: usize,
    owner: HookOwner,
}

/// Which installer claimed an address, and so what a second claim means: two bare detours is a
/// contest MinHook settles by dropping one; a bare detour on a union-owned address is a call-site
/// bug fixed by registering through the union.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HookOwner {
    /// A bare [`MhHook`] detour, holding MinHook's single slot for this address by itself.
    Bare,
    /// A handler registered through the union. The dispatcher holds the MinHook slot and every
    /// union handler on the address chains, so more of them is normal rather than a collision.
    Union,
}

impl HookOwner {
    /// How an owner is named in the collision/duplicate lines. `Bare` renders as the plain offset.
    fn label(self, detour: usize, off: &dyn Fn(usize) -> String) -> String {
        match self {
            HookOwner::Bare => off(detour),
            HookOwner::Union => format!("union handler {}", off(detour)),
        }
    }
}

/// What a registration means given what is already recorded at the same address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegistryVerdict {
    /// Nothing else holds this address and MinHook did not object: no line to print.
    Fresh,
    /// Every prior claim is the same detour by the same installer -- one owner installed twice.
    Duplicate,
    /// A different detour already holds this address, or MinHook says one does.
    Collision,
}

/// Classify a registration against the address's existing rows. Pure, so it is host-testable (the
/// recording half needs `dll_base`, a Win32 call). `MH_ERROR_ALREADY_CREATED` forces a collision
/// even with no prior row: MinHook knows an owner this registry never saw (installed before the
/// logger, or by another DLL's MinHook instance).
fn registry_verdict(
    prior: &[(usize, HookOwner)],
    detour: usize,
    owner: HookOwner,
    create_status: MH_STATUS,
) -> RegistryVerdict {
    // Every prior row is the same detour from the same installer: one owner registered twice (e.g.
    // two `Once` gates calling one install fn). Its handler is live and the fix is at the caller.
    if !prior.is_empty() && prior.iter().all(|(d, o)| *d == detour && *o == owner) {
        return RegistryVerdict::Duplicate;
    }
    if !prior.is_empty() || create_status == MH_STATUS::MH_ERROR_ALREADY_CREATED {
        return RegistryVerdict::Collision;
    }
    RegistryVerdict::Fresh
}

/// Render the incumbent list for a collision line, naming each owner's installer and offset. An
/// empty list means MinHook knows an owner this process never registered.
fn render_prior_owners(prior: &[(usize, HookOwner)], off: &dyn Fn(usize) -> String) -> String {
    prior
        .iter()
        .map(|(d, o)| o.label(*d, off))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Our DLL's load base, so detours can be reported as `dll+0xNNN` (identifiable against the map/disasm)
/// instead of an absolute pointer that shifts every launch.
fn dll_base() -> usize {
    use std::sync::OnceLock;
    static BASE: OnceLock<usize> = OnceLock::new();
    *BASE.get_or_init(|| {
        unsafe extern "system" {
            fn GetModuleHandleExW(flags: u32, addr: *const c_void, module: *mut *mut c_void)
            -> i32;
        }
        const FROM_ADDRESS: u32 = 0x4;
        const UNCHANGED_REFCOUNT: u32 = 0x2;
        let mut h: *mut c_void = null_mut();
        let anchor = dll_base as *const c_void; // any address inside our DLL
        if unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, anchor, &mut h) } != 0 {
            h as usize
        } else {
            0
        }
    })
}

fn as_dll_off(p: usize) -> String {
    let b = dll_base();
    if b != 0 && p >= b {
        format!("dll+0x{:x}", p - b)
    } else {
        format!("0x{p:x}")
    }
}

/// Record one registration and log what it means. `owner` says which installer is claiming the
/// address; see [`HookOwner`] for why a bare-vs-union incumbent is the load-bearing distinction.
fn registry_record(target: usize, detour: usize, create_status: MH_STATUS, owner: HookOwner) {
    if let Ok(mut reg) = HOOK_REGISTRY.lock() {
        let prior: Vec<(usize, HookOwner)> = reg
            .iter()
            .filter(|row| row.target == target)
            .map(|row| (row.detour, row.owner))
            .collect();
        let verdict = registry_verdict(&prior, detour, owner, create_status);
        // A row means MinHook accepted a create for this detour, so a failed create leaves none;
        // otherwise a collision's loser would be reported as a phantom owner.
        if create_status == MH_STATUS::MH_OK {
            reg.push(HookRegistration {
                target,
                detour,
                owner,
            });
        }
        drop(reg);
        let off: &dyn Fn(usize) -> String = &as_dll_off;
        match verdict {
            RegistryVerdict::Fresh => {}
            RegistryVerdict::Duplicate => hook_log(format_args!(
                "HOOK REGISTRY DUPLICATE: game addr 0x{target:x} registered again by the SAME detour {} (MH_CreateHook={create_status:?}) -- one owner installed twice, nothing is lost and the first registration is live; fix the caller, this is NOT a contested address",
                owner.label(detour, off)
            )),
            RegistryVerdict::Collision => hook_log(format_args!(
                "HOOK REGISTRY COLLISION: game addr 0x{target:x} already hooked by detour(s) [{}], NOW ALSO {} (MH_CreateHook={create_status:?}) -- only ONE binds, the loser's handler never fires (silent native-Windows race source); an incumbent named `union handler` is CHAINABLE, so register through the union instead of MinHook",
                render_prior_owners(&prior, off),
                owner.label(detour, off)
            )),
        }
    }
}

/// Record a union handler that chained onto an address the union already owns. Silent (the union
/// logs `HOOK UNION: ... now chains N handlers`); the row lets a later bare `MhHook::new` name who
/// it collides with.
fn registry_note_union_chain(target: usize, handler: usize) {
    if let Ok(mut reg) = HOOK_REGISTRY.lock() {
        reg.push(HookRegistration {
            target,
            detour: handler,
            owner: HookOwner::Union,
        });
    }
}

#[allow(non_camel_case_types)]
#[must_use]
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MH_STATUS {
    MH_UNKNOWN = -1,
    MH_OK = 0,
    MH_ERROR_ALREADY_INITIALIZED,
    MH_ERROR_NOT_INITIALIZED,
    MH_ERROR_ALREADY_CREATED,
    MH_ERROR_NOT_CREATED,
    MH_ERROR_ENABLED,
    MH_ERROR_DISABLED,
    MH_ERROR_NOT_EXECUTABLE,
    MH_ERROR_UNSUPPORTED_FUNCTION,
    MH_ERROR_MEMORY_ALLOC,
    MH_ERROR_MEMORY_PROTECT,
    MH_ERROR_MODULE_NOT_FOUND,
    MH_ERROR_FUNCTION_NOT_FOUND,
}

unsafe extern "system" {
    pub fn MH_Initialize() -> MH_STATUS;
    pub fn MH_CreateHook(
        pTarget: *mut c_void,
        pDetour: *mut c_void,
        ppOriginal: *mut *mut c_void,
    ) -> MH_STATUS;
    pub fn MH_QueueEnableHook(pTarget: *mut c_void) -> MH_STATUS;
    pub fn MH_QueueDisableHook(pTarget: *mut c_void) -> MH_STATUS;

    // The four entry points that freeze threads, linked under other names so nothing reaches them
    // except through the [`freeze_guard`] wrappers below, which keep the original names.
    #[link_name = "MH_Uninitialize"]
    fn MH_Uninitialize_unguarded() -> MH_STATUS;
    #[link_name = "MH_EnableHook"]
    fn MH_EnableHook_unguarded(pTarget: *mut c_void) -> MH_STATUS;
    #[link_name = "MH_DisableHook"]
    fn MH_DisableHook_unguarded(pTarget: *mut c_void) -> MH_STATUS;
    #[link_name = "MH_ApplyQueued"]
    fn MH_ApplyQueued_unguarded() -> MH_STATUS;
}

/// # Safety
/// Same contract as MinHook's own `MH_EnableHook`.
pub unsafe fn MH_EnableHook(pTarget: *mut c_void) -> MH_STATUS {
    let _guard = freeze_guard::hold("MH_EnableHook");
    unsafe { MH_EnableHook_unguarded(pTarget) }
}

/// # Safety
/// Same contract as MinHook's own `MH_DisableHook`.
pub unsafe fn MH_DisableHook(pTarget: *mut c_void) -> MH_STATUS {
    let _guard = freeze_guard::hold("MH_DisableHook");
    unsafe { MH_DisableHook_unguarded(pTarget) }
}

/// # Safety
/// Same contract as MinHook's own `MH_ApplyQueued`.
pub unsafe fn MH_ApplyQueued() -> MH_STATUS {
    let _guard = freeze_guard::hold("MH_ApplyQueued");
    unsafe { MH_ApplyQueued_unguarded() }
}

/// # Safety
/// Same contract as MinHook's own `MH_Uninitialize`.
pub unsafe fn MH_Uninitialize() -> MH_STATUS {
    let _guard = freeze_guard::hold("MH_Uninitialize");
    unsafe { MH_Uninitialize_unguarded() }
}

/// One process-wide lock around every MinHook entry point that suspends threads, and around every
/// union registration from its first read of the target to its enable (the read-then-patch race
/// `register_union_hook_located` describes). It nests: `MH_EnableHook` takes it again on the same
/// thread.
///
/// # The deadlock it prevents
///
/// MinHook's `Freeze()` snapshots the process (`CreateToolhelp32Snapshot`) and calls
/// `SuspendThread` on every other thread before writing a detour. Each cdylib links its own
/// MinHook, so there are as many independent freezers as DLLs, each installing concurrently from a
/// thread spawned in `DllMain`. If thread A's `Freeze` suspends thread B while B is inside
/// `SuspendThread`, on Wine (a wineserver round trip per call) B's request never completes.
/// Measured 2026-09-04 and 2026-09-08 (run br-20260908-195845-d694, wedged at +576ms during hook
/// installation): 62 threads in state `S`, wchan `anon_pipe_read` x48 including the leader,
/// wineserver idle in `do_epoll_wait`. Intermittent, because two short freeze windows must overlap.
///
/// # A named mutex, not a `static`
///
/// A `static` is per DLL, like MinHook's own lock. A named kernel mutex is one object across
/// modules, scoped to this process by name (two game instances do not serialise), and reentrant
/// for the owning thread, so a hook installed from another hook's callback cannot self-deadlock.
///
/// Every failure path proceeds unguarded: a missing hook loses a feature for the run, while an
/// unserialised freeze is a boot that usually works.
#[cfg(windows)]
mod freeze_guard {
    use core::ffi::c_void;
    use std::sync::atomic::{AtomicUsize, Ordering};

    unsafe extern "system" {
        fn CreateMutexW(
            attributes: *mut c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn ReleaseMutex(handle: *mut c_void) -> i32;
        fn GetCurrentProcessId() -> u32;
    }

    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    /// The holder died without releasing. The protected state is MinHook's own, which a dead
    /// thread cannot have left half-written here, so this counts as acquiring.
    const WAIT_ABANDONED: u32 = 0x0000_0080;
    /// Long enough for a real freeze (a snapshot plus a suspend/resume per thread, ~60 threads on
    /// Wine), short enough that a wedged holder costs one boot instead of a hang.
    const FREEZE_LOCK_TIMEOUT_MS: u32 = 5_000;

    /// The opened mutex, or `usize::MAX` once opening has failed and should not be retried.
    static HANDLE: AtomicUsize = AtomicUsize::new(0);
    const UNAVAILABLE: usize = usize::MAX;

    fn handle() -> Option<*mut c_void> {
        let cached = HANDLE.load(Ordering::Acquire);
        if cached == UNAVAILABLE {
            return None;
        }
        if cached != 0 {
            return Some(cached as *mut c_void);
        }
        // Per process, so a second running game does not serialise against this one.
        let name: Vec<u16> = format!("Local\\er-mods-rs-minhook-freeze-{}", unsafe {
            GetCurrentProcessId()
        })
        .encode_utf16()
        .chain(core::iter::once(0))
        .collect();
        let opened = unsafe { CreateMutexW(core::ptr::null_mut(), 0, name.as_ptr()) };
        if opened.is_null() {
            HANDLE.store(UNAVAILABLE, Ordering::Release);
            return None;
        }
        // A race here opens the same named object twice and leaks one handle for the life of the
        // process. Both handles name one mutex, so the guarantee holds either way; closing the
        // loser would be the bug, since another thread may already be waiting on it.
        match HANDLE.compare_exchange(0, opened as usize, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => Some(opened),
            Err(winner) => Some(winner as *mut c_void),
        }
    }

    /// Held for the duration of one freezing MinHook call.
    pub(super) struct Held(Option<*mut c_void>);

    impl Drop for Held {
        fn drop(&mut self) {
            if let Some(handle) = self.0 {
                unsafe { ReleaseMutex(handle) };
            }
        }
    }

    pub(super) fn hold(what: &str) -> Held {
        let Some(handle) = handle() else {
            return Held(None);
        };
        match unsafe { WaitForSingleObject(handle, FREEZE_LOCK_TIMEOUT_MS) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Held(Some(handle)),
            other => {
                // Proceeding is the lesser risk, but it is the shape of the deadlock this guard
                // exists to prevent, so it must not be silent.
                crate::hook_log(format_args!(
                    "HOOK FREEZE LOCK: {what} waited {FREEZE_LOCK_TIMEOUT_MS}ms for the \
                     process-wide MinHook lock and got {other:#x}; proceeding UNSERIALISED. \
                     Another module has been inside a thread freeze or a hook registration for \
                     longer than any real one takes -- see er-effects-rs-1742."
                ));
                Held(None)
            }
        }
    }
}

/// Host half: nothing to serialise, because nothing freezes.
#[cfg(not(windows))]
mod freeze_guard {
    pub(super) struct Held;
    pub(super) fn hold(_what: &str) -> Held {
        Held
    }
}

impl MH_STATUS {
    pub fn ok_context(self, _context: &str) -> Result<(), MH_STATUS> {
        self.ok()
    }

    pub fn ok(self) -> Result<(), MH_STATUS> {
        if self == MH_STATUS::MH_OK {
            Ok(())
        } else {
            Err(self)
        }
    }
}

// Build gate. Every game address in this workspace is a 2.7.2.0 rva. A detour at an address from
// another patch does not fail; it lands mid-function (when 1.17 shipped, `0x1407ada40` went from a
// prologue to `xor r15d, r15d`, and hooking it crashed boot with a backtrace blaming game code).
// MinHook refuses only bytes it cannot decode, so every detour installer asks the build first, as
// do the rva-taking byte primitives `patch_3byte_stub` and `apply_xor_ret_stub`. `write_code_byte`
// takes an absolute address its callers discover themselves, so it has no rva to gate.

/// Whether a detour may go at `target` on the build that is running.
///
/// * the address as given -- it is outside the game image (a Win32 detour, correct on every
///   build), or the running build is 2.7.2.0 and the rva is on the detour allowlist;
/// * `None` -- another build, or a game address nothing has licensed as a detour target. Refusing
///   is the only safe answer: an address from another patch is routinely mid-instruction, and a
///   data global or a call site is never a prologue.
fn resolve_target(target: usize, what: &str) -> Option<usize> {
    // The rule lives in `er-game-base` so direct calls and detours share it; the hook log still
    // gets its own line.
    let resolved = er_game_base::game_build::resolve_detour_address(target, what);
    if resolved.is_none() {
        hook_log(format_args!(
            "hook failed ({what}): refused on {} -- this address was measured on another build or \
             is not on the 2.7.2.0 detour allowlist, so installing here could detour whatever code \
             occupies it. Measure it on eldenring-deobf-1.17.2.bin and add its allowlist row, or \
             hook it through a `*_runtime_derived` entry point.",
            er_game_base::game_build::describe_build()
        ));
    }
    resolved
}

/// Original address, hook function address, and trampoline for a given hook.
pub struct MhHook {
    addr: *mut c_void,
    hook_impl: *mut c_void,
    trampoline: *mut c_void,
}

impl MhHook {
    /// # Safety
    ///
    /// Installs native code detours; caller must ensure ABI and lifetime are valid.
    pub unsafe fn new(addr: *mut c_void, hook_impl: *mut c_void) -> Result<Self, MH_STATUS> {
        let addr =
            match resolve_target(addr as usize, &format!("MhHook::new 0x{:x}", addr as usize)) {
                Some(resolved) => resolved as *mut c_void,
                None => return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION),
            };
        unsafe { Self::create(addr, hook_impl) }
    }

    /// [`MhHook::new`] for an address derived from the running image: the [`MhHook`] half of
    /// [`register_union_hook_runtime_derived`], audited against the image's `.pdata` instead of
    /// the allowlist.
    ///
    /// # Safety
    ///
    /// Same contract as [`MhHook::new`], plus: `addr` must have been derived from the running
    /// image.
    pub unsafe fn new_runtime_derived(
        addr: *mut c_void,
        hook_impl: *mut c_void,
    ) -> Result<Self, MH_STATUS> {
        #[cfg(windows)]
        {
            let what = format!("MhHook::new_runtime_derived 0x{:x}", addr as usize);
            if !detour_site::write_site_is_sound(
                addr as usize,
                detour_site::DETOUR_PATCH_BYTES,
                &what,
            ) {
                return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION);
            }
        }
        unsafe { Self::create(addr, hook_impl) }
    }

    /// [`MhHook::new_runtime_derived`] for a game function entry Arxan may have stubbed: the
    /// detour is written where [`detour_target_following_arxan`] says the code is.
    ///
    /// For a target the union dispatchers cannot carry (a float argument, or a signature that must
    /// stay exact). It takes the prologue alone, so nothing else may detour the same function.
    ///
    /// # Safety
    ///
    /// Same contract as [`MhHook::new_runtime_derived`]: `entry` must have been derived from the
    /// running image, and `hook_impl` must match the target's exact signature.
    #[cfg(windows)]
    pub unsafe fn new_following_arxan(
        entry: *mut c_void,
        hook_impl: *mut c_void,
    ) -> Result<Self, MH_STATUS> {
        let what = format!("MhHook::new_following_arxan 0x{:x}", entry as usize);
        let Some(target) = detour_target_following_arxan(entry as usize, &what) else {
            return Err(MH_STATUS::MH_ERROR_UNSUPPORTED_FUNCTION);
        };
        unsafe { Self::create(target as *mut c_void, hook_impl) }
    }

    /// The MinHook call every entry point shares; they differ only in how `addr` was established.
    ///
    /// # Safety
    ///
    /// `addr` must already be correct for the running build, by whichever of the two routes.
    unsafe fn create(addr: *mut c_void, hook_impl: *mut c_void) -> Result<Self, MH_STATUS> {
        let mut trampoline = null_mut();
        let status = unsafe { MH_CreateHook(addr, hook_impl, &mut trampoline) };
        registry_record(addr as usize, hook_impl as usize, status, HookOwner::Bare);
        status.ok_context("MH_CreateHook")?;

        Ok(Self {
            addr,
            hook_impl,
            trampoline,
        })
    }

    pub fn trampoline(&self) -> *mut c_void {
        self.trampoline
    }

    /// # Safety
    ///
    /// Enables a native detour through MinHook's queued API.
    pub unsafe fn queue_enable(&self) -> Result<(), MH_STATUS> {
        unsafe { MH_QueueEnableHook(self.addr) }.ok_context("MH_QueueEnableHook")
    }

    /// # Safety
    ///
    /// Disables a native detour through MinHook's queued API.
    pub unsafe fn queue_disable(&self) -> Result<(), MH_STATUS> {
        unsafe { MH_QueueDisableHook(self.addr) }.ok_context("MH_QueueDisableHook")
    }
}

// Raw code-patch primitives, here because both consumers (the product DLL and er-title-flow)
// depend on this crate. `apply_xor_ret_stub` is `patch_3byte_stub` with different log text, kept
// separate so the diagnostic lines stay as they are. Win32 calls use raw externs, like
// `GetModuleHandleExW` and the `MH_*` family, rather than the `windows` crate.

/// Init value for the `VirtualProtect` out-params; overwritten by the call.
const PAGE_PROTECT_UNSET: u32 = 0;
/// `PAGE_EXECUTE_READWRITE` (winnt.h), the protection a code patch needs.
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
/// Win32 `BOOL` false; `VirtualProtect` returns zero on failure.
const WIN32_FALSE: i32 = 0;
/// `-1` cast to a handle: the current-process pseudo-handle `FlushInstructionCache` accepts
/// without an `OpenProcess` round-trip.
const CURRENT_PROCESS_PSEUDO_HANDLE: isize = -1;
/// Both primitives write exactly the 3 bytes of a `[u8; 3]` stub.
const STUB_LEN: usize = 3;
const BYTE_STEP: usize = 1;
const BYTE_START: usize = 0;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualProtect(
        addr: *mut c_void,
        size: usize,
        new_protect: u32,
        old_protect: *mut u32,
    ) -> i32;
    /// Flush the CPU instruction cache after patching executable code so other threads see the
    /// new bytes (current-process pseudo-handle -1).
    fn FlushInstructionCache(process: isize, base: *const c_void, size: usize) -> i32;
}

/// Bytes touched by [`write_code_byte`]. Named so the protection, the store, and the cache flush
/// visibly agree on one length.
const ONE_CODE_BYTE: usize = 1;

/// The page operations a code-byte write performs, behind a seam so the sequence is asserted on the
/// host: a page left `PAGE_EXECUTE_READWRITE`, or a refused protection change that stores anyway,
/// is invisible to a compile check. [`Win32CodePage`] is the only production implementation.
trait CodePageOps {
    /// `VirtualProtect`: returns whether the protection change was allowed, writing the previous
    /// protection into `old_protect`.
    fn protect(&mut self, addr: usize, len: usize, new_protect: u32, old_protect: &mut u32)
    -> bool;

    /// # Safety
    ///
    /// `addr` must be writable for the duration of the call.
    unsafe fn store(&mut self, addr: usize, value: u8);

    /// Flush the instruction cache so threads already inside this code see the new byte.
    fn flush(&mut self, addr: usize, len: usize);
}

/// Shared body of [`write_code_byte`]: unlock, store, relock to the previous protection, flush.
///
/// Returns whether the protection change was allowed. A refused change returns before the store,
/// so nothing is written and no protection is left changed.
///
/// # Safety
///
/// With [`Win32CodePage`], `address` must be a byte of currently-mapped code in this process that
/// is safe to overwrite; the store is an unsynchronised write into executable memory.
unsafe fn write_code_byte_with<O: CodePageOps>(ops: &mut O, address: usize, value: u8) -> bool {
    let mut old_protect = PAGE_PROTECT_UNSET;
    if !ops.protect(
        address,
        ONE_CODE_BYTE,
        PAGE_EXECUTE_READWRITE,
        &mut old_protect,
    ) {
        hook_log(format_args!(
            "write_code_byte: VirtualProtect failed at 0x{address:x}"
        ));
        return false;
    }
    unsafe { ops.store(address, value) };
    let mut restored = PAGE_PROTECT_UNSET;
    ops.protect(address, ONE_CODE_BYTE, old_protect, &mut restored);
    ops.flush(address, ONE_CODE_BYTE);
    true
}

/// The production [`CodePageOps`]: Win32 `VirtualProtect` + `FlushInstructionCache` against the
/// current process.
#[cfg(windows)]
struct Win32CodePage;

#[cfg(windows)]
impl CodePageOps for Win32CodePage {
    fn protect(
        &mut self,
        addr: usize,
        len: usize,
        new_protect: u32,
        old_protect: &mut u32,
    ) -> bool {
        let allowed = unsafe { VirtualProtect(addr as *mut c_void, len, new_protect, old_protect) };
        allowed != WIN32_FALSE
    }

    unsafe fn store(&mut self, addr: usize, value: u8) {
        unsafe { *(addr as *mut u8) = value };
    }

    fn flush(&mut self, addr: usize, len: usize) {
        unsafe { FlushInstructionCache(CURRENT_PROCESS_PSEUDO_HANDLE, addr as *const c_void, len) };
    }
}

/// Write one byte of executable code at `address`: `PAGE_EXECUTE_READWRITE`, the store, the
/// original protection back, then an instruction-cache flush.
///
/// Returns whether `VirtualProtect` allowed the write, not whether the byte landed: another mod can
/// own the address, so a caller patching game code should read it back.
///
/// Unlike [`patch_3byte_stub`] and [`apply_xor_ret_stub`], this checks neither the build nor the
/// overwritten byte: the address is absolute and found at runtime, often in a foreign module, so
/// the caller owns the check.
///
/// # Safety
///
/// `address` must be a byte of currently-mapped code in this process that is safe to overwrite.
/// The store is unsynchronised: it is a single byte, so it cannot tear, but a thread may execute
/// the patched instruction at any point during the call.
#[cfg(windows)]
pub unsafe fn write_code_byte(address: usize, value: u8) -> bool {
    unsafe { write_code_byte_with(&mut Win32CodePage, address, value) }
}

/// Write a self-contained 3-byte return stub at `base+rva` after checking the expected first byte.
/// RWX via VirtualProtect, write, restore, icache flush. Returns true on success. Used by the
/// gate-force patches (foreground / sign-in / user-index).
///
/// The build is checked first, with `resolve_game_address` (not `resolve_detour_address`: three
/// self-contained bytes relocate nothing). The first-byte check is not a version gate: measured on
/// `eldenring-deobf-1.17.bin` at stale 1.16.2 RVAs, 1.17 held `40 53`, `02 00` and `d5 00` where
/// `0x40`, `0x40` and `0x4c` were expected, and the abort read as a changed signature while the
/// functions had moved (to 1.17 0xe58110, 0x24151c0 and 0x2411ca0). The byte check confirms the
/// entry; `detour_site::write_site_is_sound` additionally refuses an address inside another
/// function's body.
#[cfg(windows)]
pub fn patch_3byte_stub(
    base: usize,
    rva: usize,
    expected_first: u8,
    stub: [u8; STUB_LEN],
    label: &str,
) -> bool {
    let Some(address) = er_game_base::game_build::resolve_game_address(base + rva, label) else {
        hook_log(format_args!(
            "{label}: REFUSED -- rva 0x{rva:x} was measured on 2.7.2.0 and the running build is \
             not that, so writing a 3-byte stub there would overwrite whatever now occupies it"
        ));
        return false;
    };
    // One byte is not a signature: `expected_first` is `0x48`, `0x40`, `0x40` and `0x4c` at the
    // four call sites, REX prefixes that open a large fraction of the image. Measured 2026-08-30:
    // at the stale 1.16.2 RVAs on 1.17, all four targets were mid-function.
    if !detour_site::write_site_is_sound(address, STUB_LEN as u32, label) {
        return false;
    }
    let target = address as *mut u8;
    let existing = unsafe { *target };
    if existing != expected_first {
        hook_log(format_args!(
            "{label}: ABORT -- byte at 0x{address:x} is 0x{existing:x}, expected 0x{expected_first:x}"
        ));
        return false;
    }
    let mut old_protect = PAGE_PROTECT_UNSET;
    let protect_ok = unsafe {
        VirtualProtect(
            target as *mut c_void,
            STUB_LEN,
            PAGE_EXECUTE_READWRITE,
            &mut old_protect,
        )
    };
    if protect_ok == WIN32_FALSE {
        hook_log(format_args!("{label}: VirtualProtect failed"));
        return false;
    }
    let mut i = BYTE_START;
    while i < STUB_LEN {
        unsafe { *target.add(i) = stub[i] };
        i += BYTE_STEP;
    }
    let mut restored = PAGE_PROTECT_UNSET;
    unsafe { VirtualProtect(target as *mut c_void, STUB_LEN, old_protect, &mut restored) };
    unsafe {
        FlushInstructionCache(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            target as *const c_void,
            STUB_LEN,
        )
    };
    true
}

/// Put back the bytes a 3-byte stub overwrote, at `base+rva`.
///
/// Not [`patch_3byte_stub`] with swapped arguments: after a stub is written the site opens
/// `31 c0 c3`, a body rather than a prologue, so [`detour_site::write_site_is_sound`] would reject
/// it. Instead all three bytes must equal the stub this crate wrote, which declines a drifted
/// address, a build that refused the original patch, and a second restore.
///
/// Returns whether the original bytes are in place when it returns.
#[cfg(windows)]
pub fn restore_3byte_stub(
    base: usize,
    rva: usize,
    stub: [u8; STUB_LEN],
    original: [u8; STUB_LEN],
    label: &str,
) -> bool {
    let Some(address) = er_game_base::game_build::resolve_game_address(base + rva, label) else {
        hook_log(format_args!(
            "{label}: REFUSED restore -- rva 0x{rva:x} was measured on 2.7.2.0 and the running \
             build is not that, so the bytes to put back cannot be aimed at the function they \
             came from"
        ));
        return false;
    };
    let target = address as *mut u8;
    let mut i = BYTE_START;
    while i < STUB_LEN {
        let seen = unsafe { *target.add(i) };
        if seen != stub[i] {
            hook_log(format_args!(
                "{label}: DECLINED restore -- byte {i} at 0x{address:x} is 0x{seen:x}, not the \
                 0x{:x} this crate's stub put there. Either the patch never landed or something \
                 else owns these bytes; either way they are not ours to write.",
                stub[i]
            ));
            return false;
        }
        i += BYTE_STEP;
    }
    let mut old_protect = PAGE_PROTECT_UNSET;
    let protect_ok = unsafe {
        VirtualProtect(
            target as *mut c_void,
            STUB_LEN,
            PAGE_EXECUTE_READWRITE,
            &mut old_protect,
        )
    };
    if protect_ok == WIN32_FALSE {
        hook_log(format_args!("{label}: VirtualProtect failed on restore"));
        return false;
    }
    let mut i = BYTE_START;
    while i < STUB_LEN {
        unsafe { *target.add(i) = original[i] };
        i += BYTE_STEP;
    }
    let mut restored = PAGE_PROTECT_UNSET;
    unsafe { VirtualProtect(target as *mut c_void, STUB_LEN, old_protect, &mut restored) };
    unsafe {
        FlushInstructionCache(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            target as *const c_void,
            STUB_LEN,
        )
    };
    hook_log(format_args!(
        "{label}: restored 0x{address:x} to its own first {STUB_LEN} bytes"
    ));
    true
}

/// Patch a 0x48-prologue function body to `xor eax,eax; ret` (return 0) at `base+rva`, with the
/// checks of [`patch_3byte_stub`]. Used to force-offline the IsOnlineMode getter and the
/// login-readiness predicate; callers pass `ONLINE_DISABLE_EXPECTED_FIRST` / `ONLINE_DISABLE_STUB`.
#[cfg(windows)]
pub fn apply_xor_ret_stub(
    base: usize,
    rva: usize,
    expected_first: u8,
    stub: [u8; STUB_LEN],
    label: &str,
) {
    // Resolved first, as in `patch_3byte_stub`.
    let Some(address) = er_game_base::game_build::resolve_game_address(base + rva, label) else {
        hook_log(format_args!(
            "online-disable: REFUSED {label} -- rva 0x{rva:x} was measured on 2.7.2.0 and the \
             running build is not that, so writing xor eax,eax;ret there would neuter whatever now \
             occupies it"
        ));
        return;
    };
    // Audited before the byte check, as in [`patch_3byte_stub`].
    if !detour_site::write_site_is_sound(address, STUB_LEN as u32, label) {
        return;
    }
    let target = address as *mut u8;
    let existing = unsafe { *target };
    if existing != expected_first {
        hook_log(format_args!(
            "online-disable: ABORT {label} -- byte at 0x{address:x} is 0x{existing:x}, expected 0x{expected_first:x}"
        ));
        return;
    }
    let mut old_protect = PAGE_PROTECT_UNSET;
    let protect_ok = unsafe {
        VirtualProtect(
            target as *mut c_void,
            STUB_LEN,
            PAGE_EXECUTE_READWRITE,
            &mut old_protect,
        )
    };
    if protect_ok == WIN32_FALSE {
        hook_log(format_args!(
            "online-disable: VirtualProtect failed for {label}"
        ));
        return;
    }
    let mut i = BYTE_START;
    while i < STUB_LEN {
        unsafe { *target.add(i) = stub[i] };
        i += BYTE_STEP;
    }
    let mut restored = PAGE_PROTECT_UNSET;
    unsafe { VirtualProtect(target as *mut c_void, STUB_LEN, old_protect, &mut restored) };
    unsafe {
        FlushInstructionCache(
            CURRENT_PROCESS_PSEUDO_HANDLE,
            target as *const c_void,
            STUB_LEN,
        )
    };
    hook_log(format_args!(
        "online-disable: patched {label} 0x{address:x} -> xor eax,eax;ret (forces offline)"
    ));
}

#[cfg(test)]
mod tests;
