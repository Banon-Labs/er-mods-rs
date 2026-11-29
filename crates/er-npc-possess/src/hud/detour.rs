//! The HUD detour: five bytes written into the game image.
//!
//! # What is hooked
//!
//! `CS::CSFeManImp::UpdatePlayerComponents` -- 2.7.2.0 `0x140773db0` -- is the per-frame pass
//! that fills the HUD's `FrontEndViewValues` from the local player. It reads the
//! raw `WorldChrManImp+0x1e508` exactly once, into `r12`, and carries it through all 1,366
//! instructions; `WorldChrManDbg+0xb8 camOverrideChrIns` (which is how possession moves the
//! camera) is not consulted, so without this the bars keep showing the abandoned body.
//!
//! The detour calls the original unchanged, then overwrites eight ints:
//!
//! * Runes, equipment, the great rune and spell slots come from `PlayerGameData` (vtable `+0x168`)
//!   and `GetWeaponGaitemHandleBySlot` (vtable `+0x230`) during the original call and keep reading
//!   the real player; an `EnemyIns` returns 0 from `+0x230` and its `GetChrAsm` slots answer 0.
//! * The post-pass calls no game code and walks one chain the engine walks (`ChrIns+0x190` ->
//!   `+0x00`), so nothing can reach `CSSessionManager` voice chat or the quickmatch manager as a
//!   swapped `r12` would.
//! * Nothing here touches `IsMainPlayerIns`, which gates every save write; the `+0x1e508` readers
//!   (`UpdateSaveRelatedData`, `AddOrRemoveItem`, `RevivePlayer`, `UploadPcInfo`, ...) are not on
//!   this path.
//!
//! Last write wins: all eleven later `Update*` passes in `CSFeManImp::Update` were disassembled,
//! and every write to `[reg+0x84/88/8c/90/98/a4/ac/b8]` is RSP/RBP-relative stack.
//!
//! # A float argument, so not the hook union
//!
//! `void UpdatePlayerComponents(CSFeManImp* this /*rcx*/, float deltaTime /*xmm1*/)`: Ghidra's
//! signature, also visible in the prologue (`movaps xmm6,xmm1` at +0x41, feeding a `subss` against
//! a global accumulator) and at the call site (`movaps xmm1,xmm6`). `er_hook::register_shared_hook`
//! is "Not for float-arg or >4-stack-arg targets", so this is a typed [`MhHook`], recorded as
//! unshared in `scripts/me3-dll-conflicts.toml`. (The call site's `r8` load is dead setup, not a
//! third parameter.)
//!
//! With [`TARGET`] zero the detour is: call the original, load one atomic, return.

use core::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use eldenring::cs::CSChrDataModule;
use er_game_base::game_build::{describe_build, game_file_version};
use er_game_base::mem::{game_rva_for_hook, safe_read_f32, safe_read_i32, safe_read_usize};
use er_hook::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};

use crate::hud::derived::Off;
use crate::hud::layout::Layout;
use crate::hud::vitals::Source;
use crate::log::possess_log;
use crate::possess::layout::{chr_ins, modules};

/// Compile-time cross-check of this module's source offsets against `fromsoftware-rs`'s model of
/// `CSChrDataModule`, which was derived separately. The 1.16.2 named dump agrees with both
/// (`getStructure CSChrDataModule`: `hp` `+0x138`, `hpMax` `+0x13c`, `hpMaxUncapped` `+0x140`,
/// `fp` `+0x148`, `fpMax` `+0x14c`, `stamina` `+0x154`, `staminaMax` `+0x158`,
/// `recoverableHpLeft` `+0x160`).
const _: () = {
    let measured = crate::hud::layout::MEASURED.source;
    assert!(core::mem::offset_of!(CSChrDataModule, hp) == measured.hp);
    assert!(core::mem::offset_of!(CSChrDataModule, max_hp) == measured.hp_max);
    assert!(core::mem::offset_of!(CSChrDataModule, max_uncapped_hp) == measured.hp_max_uncapped);
    assert!(core::mem::offset_of!(CSChrDataModule, fp) == measured.fp);
    assert!(core::mem::offset_of!(CSChrDataModule, max_fp) == measured.fp_max);
    assert!(core::mem::offset_of!(CSChrDataModule, stamina) == measured.stamina);
    assert!(core::mem::offset_of!(CSChrDataModule, max_stamina) == measured.stamina_max);
    assert!(core::mem::offset_of!(CSChrDataModule, recoverable_hp) == measured.recoverable_hp);
};

/// `CS::CSFeManImp::UpdatePlayerComponents`, 2.7.2.0 RVA.
///
/// A `.pdata` start in `eldenring-deobf-1.17.2.bin` of length `0x16c2`, on the 2.7.2.0 detour
/// allowlist. The 21-byte prologue
/// `48 8b c4 55 56 57 41 54 41 55 41 56 41 57 48 8d a8 a8 fd ff ff` is the one 1.16.2 and 1.17
/// had, and its first five bytes are a clean rel32-free detour window. See `crate::hud::layout`
/// for the site table.
const UPDATE_PLAYER_COMPONENTS_RVA: u32 = 0x0077_3db0;

/// MinHook's trampoline back to the real function; zero until the hook is armed.
static ORIG: AtomicUsize = AtomicUsize::new(0);

/// The possessed creature's `ChrIns`, or 0 for "not possessing".
static TARGET: AtomicUsize = AtomicUsize::new(0);

/// The measured offsets for the running build, set once before the hook is enabled; a `OnceLock`
/// so the render path takes no lock.
static LAYOUT: std::sync::OnceLock<Layout> = std::sync::OnceLock::new();

/// `MhHook` for the life of the process, so the detour can be removed on unload. Its three raw
/// pointers (patched site, detour, trampoline) make it `!Send` by inference only.
struct InstalledHook(MhHook);
// SAFETY: the three pointers are process-lifetime, non-thread-affine addresses in mapped memory,
// and MinHook's enable/disable API is thread-agnostic.
unsafe impl Send for InstalledHook {}

static HOOK: Mutex<Option<InstalledHook>> = Mutex::new(None);

/// What [`install`] did, so the log and the derived report can say the same thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Install {
    /// The detour is live.
    Installed,
    /// `[hud] enabled = false`; nothing was written to the game image.
    Disabled,
    /// The running build has no measured offsets; nothing was written to the game image.
    UnmeasuredBuild,
    /// The address was refused for this build, or MinHook declined. `er-hook` has
    /// already logged `HOOK REFUSED` naming the address and the build.
    Refused,
}

impl Install {
    /// How the derived report explains this state to a player whose bars did not move.
    pub(crate) const fn off_reason(self) -> Option<Off> {
        match self {
            Self::Installed => None,
            Self::Disabled => Some(Off::Disabled),
            Self::UnmeasuredBuild => Some(Off::UnmeasuredBuild),
            Self::Refused => Some(Off::HookRefused),
        }
    }
}

/// The install outcome for the derived report, as a discriminant.
static INSTALL_OUTCOME: AtomicUsize = AtomicUsize::new(OUTCOME_NOT_ATTEMPTED);
const OUTCOME_NOT_ATTEMPTED: usize = 0;
const OUTCOME_INSTALLED: usize = 1;
const OUTCOME_DISABLED: usize = 2;
const OUTCOME_UNMEASURED: usize = 3;
const OUTCOME_REFUSED: usize = 4;

/// What [`install`] concluded; "never ran" reads as `Install::Refused`.
pub(crate) fn outcome() -> Install {
    match INSTALL_OUTCOME.load(Ordering::Acquire) {
        OUTCOME_INSTALLED => Install::Installed,
        OUTCOME_DISABLED => Install::Disabled,
        OUTCOME_UNMEASURED => Install::UnmeasuredBuild,
        _ => Install::Refused,
    }
}

fn record(outcome: Install) -> Install {
    INSTALL_OUTCOME.store(
        match outcome {
            Install::Installed => OUTCOME_INSTALLED,
            Install::Disabled => OUTCOME_DISABLED,
            Install::UnmeasuredBuild => OUTCOME_UNMEASURED,
            Install::Refused => OUTCOME_REFUSED,
        },
        Ordering::Release,
    );
    outcome
}

/// Install the detour. Called once, from the DLL's install thread.
///
/// An unmeasured build is refused here, so the log names the real reason.
pub(crate) fn install(enabled: bool) -> Install {
    if !enabled {
        possess_log(format_args!(
            "hud: [hud] enabled = false, so NO detour was installed and this DLL patches no bytes \
             of the game image. The HP/FP/stamina bars will keep showing your own character while \
             you possess something"
        ));
        return record(Install::Disabled);
    }
    let Some(layout) = Layout::for_build(game_file_version()) else {
        possess_log(format_args!(
            "hud: no measured FrontEndViewValues/CSChrDataModule offsets for {} -- the HP/FP/\
             stamina retarget is DISABLED and no detour was installed. The offsets were measured \
             on 2.7.2.0 and on no other supported build. ChrIns grew 8 bytes at \
             +0x3b8 on 1.17 with its size unchanged, so a stale offset on a new build can read \
             the neighbouring field instead of \
             faulting -- there is nothing to notice at runtime, which is why this refuses rather \
             than reuses",
            describe_build()
        ));
        return record(Install::UnmeasuredBuild);
    };
    let _ = LAYOUT.set(layout);

    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            possess_log(format_args!("hud: MH_Initialize failed: {status:?}"));
            return record(Install::Refused);
        }
    }

    // `MhHook::new` checks the build and the 2.7.2.0 detour allowlist itself.
    let target = match game_rva_for_hook(UPDATE_PLAYER_COMPONENTS_RVA) {
        Ok(address) => address,
        Err(why) => {
            possess_log(format_args!("hud: could not find the game module: {why}"));
            return record(Install::Refused);
        }
    };

    let hook = match unsafe {
        MhHook::new(
            target as *mut c_void,
            update_player_components_hook as *mut c_void,
        )
    } {
        Ok(hook) => hook,
        Err(status) => {
            possess_log(format_args!(
                "hud: MhHook::new(CSFeManImp::UpdatePlayerComponents @0x{target:x}) failed: \
                 {status:?} -- the HP/FP/stamina bars will keep showing your own character. On an \
                 unrecognised build this is the CORRECT outcome: er-hook refuses an address it \
                 cannot verify rather than detouring whatever code now occupies it, and logs HOOK \
                 REFUSED beside this line"
            ));
            return record(Install::Refused);
        }
    };

    // Before the enable: the detour can fire on the next frame.
    ORIG.store(hook.trampoline() as usize, Ordering::Release);
    if let Err(status) = unsafe { hook.queue_enable() } {
        possess_log(format_args!("hud: queue_enable failed: {status:?}"));
        ORIG.store(0, Ordering::Release);
        return record(Install::Refused);
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {}
        status => {
            possess_log(format_args!("hud: MH_ApplyQueued failed: {status:?}"));
            ORIG.store(0, Ordering::Release);
            return record(Install::Refused);
        }
    }
    if let Ok(mut guard) = HOOK.lock() {
        *guard = Some(InstalledHook(hook));
    }
    possess_log(format_args!(
        "hud: CSFeManImp::UpdatePlayerComponents detour INSTALLED at 0x{target:x} -- while \
         something is possessed the HP, FP and stamina bars read that creature; runes, equipment, \
         the great rune and the spell slots are deliberately left reading your own character, \
         because a creature has no PlayerGameData to supply them"
    ));
    record(Install::Installed)
}

/// Point the bars at `chr_ins`. Idempotent, one relaxed store, safe to call every frame.
pub(crate) fn follow(chr_ins: usize) {
    TARGET.store(chr_ins, Ordering::Release);
}

/// Give the bars back to the real player.
///
/// Infallible; the first teardown step.
pub(crate) fn stop() {
    TARGET.store(0, Ordering::Release);
}

/// Read the possessed creature's vitals right now, for the derived report.
///
/// `None` when nothing is possessed or the module chain does not read back.
pub(crate) fn read_source(chr_ins: usize) -> Option<Source> {
    let layout = LAYOUT.get()?;
    read_vitals(chr_ins, layout)
}

/// Disarm, and remove the detour if this DLL is genuinely being unloaded.
///
/// `process_exiting` is `DllMain`'s `lpReserved != NULL`. On exit, `MH_QueueDisableHook`'s thread
/// suspension under the loader lock can hang, so it only disarms; on a real `FreeLibrary` the five
/// bytes must come out. The disarm runs first either way.
pub(crate) fn shutdown(process_exiting: bool) {
    stop();
    ORIG.store(0, Ordering::Release);
    if process_exiting {
        return;
    }
    let Ok(mut guard) = HOOK.lock() else {
        return;
    };
    let Some(hook) = guard.take() else {
        return;
    };
    if unsafe { hook.0.queue_disable() }.is_ok() {
        let _ = unsafe { MH_ApplyQueued() };
    }
}

/// `void UpdatePlayerComponents(CSFeManImp*, float)` -- see the module docs for where the float
/// comes from and why it is in the signature rather than dropped.
type UpdatePlayerComponentsFn = unsafe extern "system" fn(usize, f32);

/// The detour. Runs on the game's render path, once a frame, forever.
unsafe extern "system" fn update_player_components_hook(fe_man: usize, delta_time: f32) {
    let orig = ORIG.load(Ordering::Acquire);
    if orig == 0 {
        // Only between `MH_ApplyQueued` failing and the rollback; one stale frame.
        return;
    }
    unsafe {
        core::mem::transmute::<usize, UpdatePlayerComponentsFn>(orig)(fe_man, delta_time);
    }

    let creature = TARGET.load(Ordering::Acquire);
    if creature == 0 || fe_man == 0 {
        return;
    }
    let Some(layout) = LAYOUT.get() else {
        return;
    };
    let Some(source) = read_vitals(creature, layout) else {
        // A despawning creature: leave the player's values rather than write partially.
        return;
    };
    write_view(fe_man, layout, &source);
}

/// Walk `ChrIns+0x190` -> `+0x00` and read the eight fields.
///
/// Through `safe_read_*`, so a broken chain answers `None` on the render thread.
fn read_vitals(chr_ins: usize, layout: &Layout) -> Option<Source> {
    let container = unsafe { safe_read_usize(chr_ins + chr_ins::MODULES) }?;
    let data = unsafe { safe_read_usize(container + modules::DATA) }?;
    let source = &layout.source;
    Some(Source {
        hp: unsafe { safe_read_i32(data + source.hp) }?,
        hp_max: unsafe { safe_read_i32(data + source.hp_max) }?,
        hp_max_uncapped: unsafe { safe_read_i32(data + source.hp_max_uncapped) }?,
        recoverable_hp: unsafe { safe_read_f32(data + source.recoverable_hp) }?,
        fp: unsafe { safe_read_i32(data + source.fp) }?,
        fp_max: unsafe { safe_read_i32(data + source.fp_max) }?,
        stamina: unsafe { safe_read_i32(data + source.stamina) }?,
        stamina_max: unsafe { safe_read_i32(data + source.stamina_max) }?,
    })
}

/// Overwrite the eight ints in `FrontEndViewValues`.
///
/// Probe-read first, as in `possess::game`; one probe covers all eight (0x34 bytes apart in one
/// sub-object).
fn write_view(fe_man: usize, layout: &Layout, source: &Source) {
    let view = layout.view;
    if unsafe { safe_read_i32(fe_man + view.player_hp) }.is_none() {
        return;
    }
    let values = source.view();
    for (offset, value) in [
        (view.player_hp, values.player_hp),
        (view.max_recoverable_hp, values.max_recoverable_hp),
        (view.hp_max, values.hp_max),
        (view.hp_max_uncapped, values.hp_max_uncapped),
        (view.fp, values.fp),
        (view.fp_max, values.fp_max),
        (view.stamina, values.stamina),
        (view.stamina_max, values.stamina_max),
    ] {
        // SAFETY: `fe_man` is the `CSFeManImp` the game just finished writing these same eight
        // fields through, and the probe above proved the sub-object is mapped. Each offset is a
        // 4-byte `int` inside it, taken from the curated `FrontEndViewValues` struct.
        unsafe { ((fe_man + offset) as *mut i32).write(value) };
    }
}
