//! Every surface that picks a save, and the dim cover that owns the file dialog's
//! z-order.
//!
//! Four surfaces answer one question. The in-game rows (`SAVE_PICKER_*`) stage a
//! container into the native list; the OS file dialog (`SAVE_PICKER_OS_*`) counts dialogs
//! and is shared by all three intents; the missing-save boot pick
//! (`SAVE_PICKER_OS_BOOT_*`) counts the boot intent's own outcomes, where a cancel quits
//! the game rather than backing out of a menu; and the dim overlay (`SAVE_PICKER_DIM_*`)
//! is the borderless window the dialog is owned to, so its stacking over the game is a
//! measurement rather than a race.
//!
//! Re-exported from `er_telemetry_core::counters` with a glob.

use std::sync::atomic::AtomicUsize;

pub static SAVE_PICKER_MODE_ACTIVE: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_REOPEN_PENDING: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_OPEN_SLOTS_PENDING: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_ACTION_OBJ: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_OPEN_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_REPOPULATE_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_PICK_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_PICK_REJECT_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_RESUBMIT_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_CANCEL_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_STAGED_ROW_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Times the game's own `CS::ProfileSummary` records were restored over the picker's staged
/// browse-row labels (telemetry oracle `oracle_save_picker_row_records_restored`; cumulative).
///
/// Pair it with `oracle_save_picker_open_count`: fewer restores than opens means staged labels were
/// left in a game-owned structure (which shows `[..] EldenRing` and `[ new ]` as character names
/// on loading screens).
pub static SAVE_PICKER_ROW_RECORDS_RESTORED: AtomicUsize = AtomicUsize::new(0);
/// Of those restores, the ones that could not write the snapshot back because the live
/// `CS::ProfileSummary` allocation is no longer the one it was taken from
/// (`oracle_save_picker_row_records_restore_unwritable`). The latch is still cleared (writing into
/// whatever now occupies the address would be worse), so non-zero means some records stayed stale.
pub static SAVE_PICKER_ROW_RECORDS_RESTORE_UNWRITABLE: AtomicUsize = AtomicUsize::new(0);
/// Staged-row restores that were postponed because `GameDataMan+0x78` read as 0 -- the live
/// summary is unreadable this frame, which is normal through the clean-title window
/// (`oracle_save_picker_row_records_restore_deferred`). The snapshot stays armed and the per-frame
/// sweep retries, so a non-zero here is expected and only interesting beside a non-zero
/// `_restore_unwritable`.
pub static SAVE_PICKER_ROW_RECORDS_RESTORE_DEFERRED: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_REBUILD_PENDING_DIALOG: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_LIST_BUILDER_INSTALLED: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_LIST_BUILDER_RESTAGE_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Which file-picker surface this session runs: 0 = the in-game `05_010` browser (default),
/// 1 = the OS common file dialog (`er-quickload.toml os_native_save_picker = true`).
///
/// Latched once from `init_runtime_config`, so it is exported even when no picker opens. The other
/// `SAVE_PICKER_OS_*` counters mean something only when this reads 1.
pub static SAVE_PICKER_SURFACE: AtomicUsize = AtomicUsize::new(0);
/// 1 while an OS common file dialog is up and blocking the thread that owns the menu pump.
///
/// Three uses: the re-entrancy claim (compare-exchange, so a message comdlg32 dispatches back into
/// our row-action detour cannot open a second dialog), the freeze predicate for
/// `SAVE_FLOW_STAGE_TICKS`, and the stage-3 "a browser is live" term. A guard's `Drop` clears it.
pub static SAVE_PICKER_OS_DIALOG_OPEN: AtomicUsize = AtomicUsize::new(0);
/// Game-task ticks whose `SAVE_FLOW_STAGE_TICKS` accrual was suppressed because a dialog was open.
///
/// `> 0` proves the game task kept ticking while the menu pump was blocked (so save-flow deadlines
/// would otherwise expire under a browsing user); `== 0` with a dialog open says the whole frame
/// stalled with the pump.
pub static SAVE_PICKER_OS_TICKS_FROZEN: AtomicUsize = AtomicUsize::new(0);
/// OS common file dialogs opened this session.
pub static SAVE_PICKER_OS_OPEN_COUNT: AtomicUsize = AtomicUsize::new(0);
/// OS dialogs that closed returning a path we accepted.
pub static SAVE_PICKER_OS_CLOSED_WITH_PATH: AtomicUsize = AtomicUsize::new(0);
/// OS dialogs the user cancelled (`FALSE` with `CommDlgExtendedError() == 0`).
pub static SAVE_PICKER_OS_CANCEL_COUNT: AtomicUsize = AtomicUsize::new(0);
/// OS dialogs comdlg32 failed (`FALSE` with a non-zero extended error), and the last such error.
/// Distinguished from a cancel because only a failure is a bug of ours, and neither reopens.
pub static SAVE_PICKER_OS_ERROR_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_OS_LAST_ERROR: AtomicUsize = AtomicUsize::new(0);
/// Picks the shared save-validity predicate rejected, and the last `PickRejection as usize`.
pub static SAVE_PICKER_OS_REJECT_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_OS_LAST_REJECT_REASON: AtomicUsize = AtomicUsize::new(0);
/// Dialog reopens after an invalid pick, and 1 if the bound was ever hit.
///
/// The bound stops a comdlg32 that fails instantly (Wine's is a reimplementation) from spinning the
/// reopen loop on the menu-pump thread. Exhaustion takes the cancel path.
pub static SAVE_PICKER_OS_REOPEN_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_OS_REOPEN_EXHAUSTED: AtomicUsize = AtomicUsize::new(0);
/// The `hwndOwner` handed to comdlg32 (0 = none found).
///
/// The dim cover whenever one is up (an owned window is always above its owner, so the picker is
/// structurally in front of the blur), otherwise the game window (the boot arm, which raises no
/// cover, or a cover that did not come up in time). See `SAVE_PICKER_OS_OWNER_IS_COVER`.
pub static SAVE_PICKER_OS_OWNER_HWND: AtomicUsize = AtomicUsize::new(0);
/// 1 when the last dialog was owned by the dim cover, 0 when it fell back to the ER window.
///
/// Whether the z-order guarantee held for an open. A System>Quit open with
/// `SAVE_PICKER_DIM_ARM_COUNT` advancing but `is_cover = 0` means the cover did not come up inside
/// `SAVE_PICKER_DIM_ARM_WAIT_MS`.
pub static SAVE_PICKER_OS_OWNER_IS_COVER: AtomicUsize = AtomicUsize::new(0);
/// Save-like `CreateFileW` opens observed while a dialog was open. Attribution for the shell
/// browsing traffic that otherwise pollutes the save CreateFileW diagnostics.
pub static SAVE_PICKER_OS_SAVELIKE_OPENS: AtomicUsize = AtomicUsize::new(0);

// ---- OS picker at the missing-save boot (startup_hooks/save_picker_boot.rs) ----
//
// The boot intent's outcomes (the `SAVE_PICKER_OS_*` family counts dialogs for all intents): at a
// missing-save boot a cancel quits the game.

/// Where the boot missing-save pick stands. `0` idle (nothing opened, or not a missing-save boot),
/// `1` a surface owns the pick, `2` a file was accepted and the character sub-picker owns it,
/// `3` the user cancelled the OS dialog and the game is quitting, `4` comdlg32 was unusable and the
/// in-game browser took the pick over.
pub static SAVE_PICKER_OS_BOOT_STATE: AtomicUsize = AtomicUsize::new(0);
/// Boot OS dialogs this session. At a missing-save boot exactly one open is ever started, so `> 1`
/// means the one-shot latch leaked and the reopen loop this design exists to prevent came back.
pub static SAVE_PICKER_OS_BOOT_OPEN_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Boot OS picks that cleared the shared validity predicate and reached the character sub-picker.
pub static SAVE_PICKER_OS_BOOT_PICK_COUNT: AtomicUsize = AtomicUsize::new(0);
/// The acceptance oracle for the boot cancel path: the user pressed Cancel on the boot OS dialog
/// and the game is quitting.
///
/// Only trustworthy when `SAVE_PICKER_BOOT_TELEMETRY_FLUSHED` reads 1. When it reads 0 this field
/// is whatever it was before the cancel, and `er-quickload-bootstrap.jsonl`'s
/// `boot_picker_cancel_exit` record is the outcome instead.
pub static SAVE_PICKER_OS_BOOT_CANCEL_EXIT_COUNT: AtomicUsize = AtomicUsize::new(0);
/// 1 once the picker thread is calling `ExitProcess(0)` (the picker thread performs the exit; the
/// game task has stopped ticking by then).
pub static SAVE_PICKER_OS_BOOT_EXIT_PERFORMED: AtomicUsize = AtomicUsize::new(0);
/// Times the boot OS surface gave up and handed the pick to the in-game browser (comdlg32 failed,
/// the reopen bound was exhausted, or the core `CreateFileW` detour never went live). Non-zero says
/// the user still got a picker, which is why this is a fallback and not a failure.
pub static SAVE_PICKER_OS_BOOT_FALLBACK_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Ticks the boot OS open was deferred waiting for the core `CreateFileW` detour to go live. The
/// wait is bounded; on exhaustion the in-game browser takes over rather than the boot stranding.
pub static SAVE_PICKER_OS_BOOT_DEFER_TICKS: AtomicUsize = AtomicUsize::new(0);
/// Did the picker thread manage to refresh the telemetry file before quitting?
///
/// `1` the file you are reading describes the cancel. `0` the flush could not run (the state mutex
/// was held by a thread that is not giving it back), so **every other field in this file predates
/// the cancel** and only `er-quickload-bootstrap.jsonl` plus the debug log describe the outcome
/// (run pr109-boot-oscancel-20260730-110704: a working cancel over a file 12s stale read
/// `boot_state = OPEN`, `cancel_exit_count = 0`).
pub static SAVE_PICKER_BOOT_TELEMETRY_FLUSHED: AtomicUsize = AtomicUsize::new(0);
/// `GAME_TASK_TICKS_TOTAL` sampled by the PICKER thread when the boot dialog opened, and again when
/// the user answered it: equal values mean the game task did not tick while the dialog was up.
pub static SAVE_PICKER_BOOT_GAME_TICKS_AT_OPEN: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_BOOT_GAME_TICKS_AT_ANSWER: AtomicUsize = AtomicUsize::new(0);

// ---- OS-picker dim overlay (save_picker_dim_overlay.rs) ----
//
// Separate from `SAVE_PICKER_OVERLAY_*`, which belongs to the DLL-drawn startup picker
// (`gpu_readback/save_picker_overlay.rs`).
//
/// 1 while the dim overlay is armed (a blocking OS dialog is up and we are covering the game).
/// Cleared by the arming guard's `Drop`, so an unwind through the dialog cannot strand it.
pub static SAVE_PICKER_DIM_ARMED: AtomicUsize = AtomicUsize::new(0);
/// Arms and disarms. They must end equal; `arm - disarm == 1` with the process alive is a stranded
/// fullscreen dim, which is worse than not having the feature at all.
pub static SAVE_PICKER_DIM_ARM_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_DIM_DISARM_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Frames pushed to the compositor via `UpdateLayeredWindow` while armed.
///
/// The game/menu thread is blocked inside comdlg32 for the dialog's life, so this advancing proves
/// the animation ticked on a thread we own.
pub static SAVE_PICKER_DIM_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// `SAVE_PICKER_DIM_FRAMES` (process-cumulative) sampled at the start of the current arm, so the
/// disarm can report this arm's frames. Written by the arming thread before the generation bump, so
/// the overlay thread cannot have pushed a frame of the new arm yet.
pub static SAVE_PICKER_DIM_FRAMES_AT_ARM: AtomicUsize = AtomicUsize::new(0);
/// Wall-clock milliseconds of the last completed armed interval (arm -> disarm). Pairs with the
/// dialog's own `after=Nms` log line: the two must agree, or the dim did not bracket the call.
pub static SAVE_PICKER_DIM_ALIVE_MS: AtomicUsize = AtomicUsize::new(0);
/// Why the last disarm happened: 1 = the dialog returned (normal), 2 = arming failed and rolled
/// back, 3 = the overlay thread bailed out and hid the window itself.
pub static SAVE_PICKER_DIM_TEARDOWN_REASON: AtomicUsize = AtomicUsize::new(0);
/// Furthest overlay-thread init stage reached: 1 = thread, 2 = class, 3 = window, 4 = DIB,
/// 5 = render loop entered. Anything below 5 says where bring-up died.
pub static SAVE_PICKER_DIM_STAGE: AtomicUsize = AtomicUsize::new(0);
/// Our overlay window, and the ER window we sized/stacked against.
pub static SAVE_PICKER_DIM_HWND: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_DIM_GAME_HWND: AtomicUsize = AtomicUsize::new(0);
/// `UpdateLayeredWindow` calls that returned an error while armed.
pub static SAVE_PICKER_DIM_UPDATE_FAILS: AtomicUsize = AtomicUsize::new(0);
/// Z-order oracle, sampled while armed: the top-down z-order ordinal of our overlay, of the ER
/// window, and of the foreign foreground window (the OS dialog). `usize::MAX` = not found.
///
/// The contract is `foreign < self < game`: the dialog above us, us above the game. `self > game`:
/// the dim is behind the game; `self < foreign`: the dim covers the dialog.
pub static SAVE_PICKER_DIM_Z_SELF: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_GAME: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_FOREIGN: AtomicUsize = AtomicUsize::new(usize::MAX);
/// The foreground window seen while armed that is neither ours nor the game's -- i.e. comdlg32's.
/// 0 means no foreign foreground window was ever observed while the dim was up.
pub static SAVE_PICKER_DIM_FOREIGN_FG_HWND: AtomicUsize = AtomicUsize::new(0);
/// Frames whose sampled z-order violated the cover's contract while armed, counted separately for
/// the two ways it can break.
///
/// Counters rather than snapshots: `SAVE_PICKER_DIM_Z_*` carry only the most recent frame, taken
/// as the dialog tears down. `0` across a run with frames pushed proves the stacking held.
///
/// - `_Z_COVERING_DIALOG` (`self_z < foreign_z`): the dim lies over the dialog's controls. Any
///   non-zero value is a failure of the z-order fix.
/// - `_Z_BEHIND_GAME` (`self_z >= game_z`): the cover is invisible but the dialog stays usable; a
///   cosmetic failure.
///
/// Unknown ordinals (`usize::MAX`) count in neither (a window dropping out of the z-chain while
/// being created or destroyed).
pub static SAVE_PICKER_DIM_Z_BEHIND_GAME: AtomicUsize = AtomicUsize::new(0);
pub static SAVE_PICKER_DIM_Z_COVERING_DIALOG: AtomicUsize = AtomicUsize::new(0);
/// The first offending sample of each kind: the `(self, game, foreign)` ordinals that broke the
/// contract, plus the milliseconds between that arm's cover coming up and the break. `usize::MAX`
/// (emitted as `-1`) means that kind never fired.
///
/// The timing separates a bring-up transient (breaks at `+0ms`, then settles) from a stacking that
/// never took (still breaking hundreds of milliseconds in).
///
/// First-wins: `_FIRST_SELF` is the claim ticket, taken by a `compare_exchange` off the `usize::MAX`
/// sentinel, and only the winning sample writes the other three. A violating sample always has a
/// known `self_z`, so the sentinel cannot collide with a real value.
pub static SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_SELF: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_GAME: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_FOREIGN: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_MS: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_SELF: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_GAME: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_FOREIGN: AtomicUsize =
    AtomicUsize::new(usize::MAX);
pub static SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_MS: AtomicUsize = AtomicUsize::new(usize::MAX);
/// Frames whose push had to fall back to a full-surface upload because the dirty-rectangle path was
/// refused. The cover is a mostly-static image with a small animating mark, so pushing only the
/// mark's rectangle is what keeps the pulse smooth; a run where this equals the frame count is a run
/// whose animation is paying a full-screen upload per frame (measured: ~9fps on a 3846x2172 window).
pub static SAVE_PICKER_DIM_FULL_PUSHES: AtomicUsize = AtomicUsize::new(0);
/// Result of the one bring-up push of `UpdateLayeredWindow`, done at attach on a hidden,
/// fully-transparent 1x1 layer: 0 = not attempted, 1 = accepted, 2 = rejected.
///
/// `UpdateLayeredWindow` is the API here Wine could plausibly not implement as needed; proving it at
/// attach shows a broken environment even in a run that never opens a picker.
pub static SAVE_PICKER_DIM_SELFTEST: AtomicUsize = AtomicUsize::new(0);
// ---- Cover ownership + arm handshake ----
//
// The relations are structural (game owns cover, cover owns dialog): an unowned popup raised with
// `HWND_TOP` could land behind comdlg32's window and be dragged off the game. These prove they took.
//
/// Did the cover get installed as an owned window of the ER window? 0 = never attempted (no game
/// window known), 1 = `SetWindowLongPtrW(GWLP_HWNDPARENT)` stored and the owner read back equal,
/// 2 = attempted and the read-back did not match. A read-back because `SetWindowLongPtrW` returns
/// the previous value, which is 0 both for "no owner" and for failure.
pub static SAVE_PICKER_DIM_OWNER_SET: AtomicUsize = AtomicUsize::new(0);
/// The owner HWND read back out of the cover's `GWLP_HWNDPARENT`. Equal to
/// `SAVE_PICKER_DIM_GAME_HWND` is the proof the attachment took; 0 with `_owner_set = 2` says the
/// store was silently dropped.
pub static SAVE_PICKER_DIM_OWNER_READBACK: AtomicUsize = AtomicUsize::new(0);
/// Milliseconds the arming thread waited for the overlay thread to report the cover up at the
/// game's geometry, on the last arm.
///
/// The arm blocks on this handshake so the cover is up before `GetOpenFileNameW` creates its window;
/// tens of milliseconds is expected (one overlay frame plus the full-screen DIB fill).
pub static SAVE_PICKER_DIM_ARM_WAIT_MS: AtomicUsize = AtomicUsize::new(0);
/// Arms that hit the handshake deadline instead of the cover reporting ready. Non-zero means the
/// overlay thread is wedged or too slow, the dialog fell back to owning itself to the game window,
/// and the stacking for those opens is a race again -- not a silent degradation.
pub static SAVE_PICKER_DIM_ARM_WAIT_TIMEOUTS: AtomicUsize = AtomicUsize::new(0);
/// Frames on which the cover was found to have drifted off the ER window's rect and was snapped
/// back (a Wayland compositor with a move-modifier can drag any toplevel despite ownership).
pub static SAVE_PICKER_DIM_REANCHOR_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Why the missing-save picker was last armed, as an `er_save_picker_core::MissingSaveReason`
/// code (telemetry oracle `oracle_missing_save_reason`; 0 means no arming site recorded one).
///
/// Eight paths arm the picker; this tells, for example, a boot with no save on disk from a boot
/// whose load this mod never issued.
pub static MISSING_SAVE_PICKER_ARM_REASON: AtomicUsize = AtomicUsize::new(0);
/// Times a reason was recorded, cumulative (`oracle_missing_save_reason_arms`). Greater than 1
/// means the picker was armed more than once in a session, which a re-arm after a failed pick
/// does legitimately; `_reason` alone only remembers the latest.
pub static MISSING_SAVE_PICKER_ARM_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Arms that named no reason (`oracle_missing_save_reason_unrecorded`). Non-zero is a defect in
/// the arming path, not a state any save can produce: the picker replaced the title and no
/// caller claimed it. It is counted rather than logged so a run proves its absence.
pub static MISSING_SAVE_PICKER_UNRECORDED_ARMS: AtomicUsize = AtomicUsize::new(0);
/// Times the picker was re-armed after a save the user picked failed to load
/// (`oracle_missing_save_repick_count`). The first arm hands the user a choice; this counts the
/// times that choice turned out not to work and the picker came back rather than dead-ending.
pub static MISSING_SAVE_PICKER_REPICK_COUNT: AtomicUsize = AtomicUsize::new(0);
