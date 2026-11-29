//! Puts a line or two of text on the game's own auto-closing announcement surface (the one that
//! says "Grace discovered"): it scrolls, expires, and never waits for input, unlike the
//! `showPopupMenu` modal this replaced. `er_gfx::announce_notice::make_notice_two_line` makes a
//! `\n` in [`show`]'s text break the line; word wrap stays off.
//!
//! `CS::AnnounceMessage` can carry text directly, so no FMG entry is needed, and
//! `FeSystemAnnounceView` owns `systemAnnounceScrollBufferTimer` and `systemAnnounceScrollCount`.
//!
//! # How the message gets in without the queue
//!
//! `FeSystemAnnounceView::Update` drains the view-model's queue only when its own embedded message
//! is inactive, disassembled on 1.16.2 at `0x1408c481a` (addresses in this file are 1.16.2 unless
//! labelled 2.7.2.0):
//!
//! ```text
//!   cmpb $0x0, 0xb10(%rbx)     ; if (!view->msg.is_active)
//!   call 0x140841b00           ;     popped = queue.pop()
//!   call 0x1408c4710           ;     view->msg = *popped
//!   movb $0x1, 0xb50(%rbx)     ;     announcePlayState = Load
//!   cmpb $0x0, 0xb10(%rbx)     ; if (view->msg.is_active)
//!   call 0x1408c48c0           ;     display step
//! ```
//!
//! So filling `view->msg` ourselves is the state a successful pop would have left. The queue's push
//! is `CS::FeSystemAnnounceViewModel::PushMessageForDisplay`, 1.16.2 `0x140841b60`,
//! `bool(FeSystemAnnounceViewModel*, wchar_t*)` (a bounds test `queue.size + 1 < 10` and a push;
//! called by `CS::CSNetMan::Update`, 1.16.2 `0x1401cca70`), unused because it would queue our line
//! behind the engine's.
//!
//! # Where the text comes from
//!
//! The display step's `Load` case picks the string like this (1.16.2 `0x1408c48c0`):
//!
//! ```text
//!   text = msg->field8_0x8;                       // +0x08, a raw wchar_t*
//!   if (text == NULL) {                           // only then, the embedded DLString
//!       text = &msg->text.string;                 // SSO: inline buffer...
//!       if (msg->text.capacity > 7) text = *text; // ...or the heap pointer
//!   }
//!   FUN_14074a000(&view->textWidget, text);
//! ```
//!
//! [`MSG_TEXT_POINTER_OFFSET`] is used verbatim when non-null, so pointing it at our own buffer is
//! the engine's primary path. `DLString::assign` on `msg->text` drew an empty banner (live,
//! 2026-08-12): the view's embedded message is all zeroes, allocator included, until the game
//! announces something, so `assign` copied nothing and the SSO branch read a zeroed buffer.
//!
//! # Buffer lifetime
//!
//! The game never owns the pointer: `AnnounceMessage`'s copy (`0x1408c4710`) propagates
//! `field8_0x8` by value and `Dequeue` only clears `is_active`. So the buffer is leaked: tens of
//! messages under 200 bytes per session, and a buffer never freed cannot dangle.

#[cfg(windows)]
use std::sync::atomic::{AtomicUsize, Ordering};

/// `CS::FeSystemAnnounceView::Update`, 2.7.2.0 `0x1408c5e10` (1.16.2 `0x1408c47c0`). Hooked to
/// learn the live view, which is otherwise reachable only by walking `CSMenuMan`'s window list.
///
/// The opening is byte-identical across every build since 1.16.2 --
/// `40 53 48 83 ec 30 0f 29 74 24 20` (`push rbx; sub rsp,0x30; movaps [rsp+0x20],xmm6`) -- and
/// on 2.7.2.0 the body still reads `CSMenuMan+0x798` and `view+0xb10`, so the offsets below hold.
pub const UPDATE_RVA: usize = 0x8c_5e10;

// `UPDATE_PROLOGUE`, assembled from named `iced-x86` instructions by this crate's `build.rs`, which
// checks them against `eldenring-deobf-1.17.2.bin` when a copy is present.
include!(concat!(env!("OUT_DIR"), "/generated_announce_prologues.rs"));

/// Offsets into `FeSystemAnnounceView`, from the 1.16.2 dump's own struct definition.
pub const MSG_OFFSET: usize = 0x0b10;
/// `AnnounceMessage +0x08` — a raw `wchar_t*` the display step prefers over the embedded string
/// (the dump types it `ulonglong`).
pub const MSG_TEXT_POINTER_OFFSET: usize = 0x08;
/// `AnnounceMessage::text`, a `DLString<wchar_t>`: the fallback path's offset, never written.
pub const MSG_TEXT_OFFSET: usize = 0x10;
/// `announcePlayState`, written as a byte by the game (`movb $0x1`), not as the enum's full width.
pub const PLAY_STATE_OFFSET: usize = 0x0b50;

/// `FeSystemAnnounceView +0xb64` — how far the loaded text overflows its field, in pixels. The
/// `Load` case stores 1.16.2 `FUN_14074a140`'s result here and `Scrolling` advances toward it;
/// 1.16.2 `FUN_140d82660` returns `textWidth - (fieldRight - fieldLeft)`. Live: "Rejected Castle
/// Front (elsewhere)" measured -1418 on a 1728 px field (310 px of text). An empty string measures
/// `-fieldWidth`; zero means the GFx object is not a live text field.
pub const TEXT_OVERFLOW_OFFSET: usize = 0x0b64;

/// The notice field's width, the baseline added back to recover the text's own width.
pub const NOTICE_FIELD_WIDTH_PX: i32 = er_gfx::announce_notice::NOTICE_FIELD_WIDTH_PX;
/// `+0xb5c` — whether the measured text is long enough to need scrolling (diagnostic only).
pub const TEXT_NEEDS_SCROLL_OFFSET: usize = 0x0b5c;

/// Frames to wait before measuring: `Load` runs on the next `Update` after the play state is armed,
/// and its value persists until the next `Load`.
pub const MEASURE_DELAY_FRAMES: usize = 3;
/// The value Update writes when it has just loaded a message: `SystemAnnounceViewModelState::Load`.
pub const PLAY_STATE_LOAD: u8 = 1;

/// The longest message we will send, a display bound: the surface scrolls.
pub const MAX_CHARS: usize = 96;

#[cfg(windows)]
static LIVE_VIEW: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static ORIG_UPDATE: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static SHOWN: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static REFUSALS: AtomicUsize = AtomicUsize::new(0);
/// Frames left before the pending notice is measured; 0 means nothing is waiting.
#[cfg(windows)]
static MEASURE_COUNTDOWN: AtomicUsize = AtomicUsize::new(0);
/// Notices whose text measured a width of zero -- i.e. drew an empty banner.
#[cfg(windows)]
static MEASURED_EMPTY: AtomicUsize = AtomicUsize::new(0);
/// Notices whose text measured a non-zero width.
#[cfg(windows)]
static MEASURED_DRAWN: AtomicUsize = AtomicUsize::new(0);

/// How the last notices actually measured: `(drawn, empty)`. `empty > 0` is a blank banner; both
/// zero with `SHOWN > 0` means the measurement never ran.
#[cfg(windows)]
#[must_use]
pub fn measurement_tally() -> (usize, usize) {
    (
        MEASURED_DRAWN.load(Ordering::SeqCst),
        MEASURED_EMPTY.load(Ordering::SeqCst),
    )
}

#[cfg(not(windows))]
#[must_use]
pub fn measurement_tally() -> (usize, usize) {
    (0, 0)
}

/// Read back what the game measured for the notice we placed, a few frames after placing it.
/// Called every frame from the filter tick.
///
/// # Safety
///
/// Game thread. Reads two scalars out of the live view; both are fault-closed.
#[cfg(windows)]
pub fn poll_measurement() {
    let remaining = MEASURE_COUNTDOWN.load(Ordering::SeqCst);
    if remaining == 0 {
        return;
    }
    if MEASURE_COUNTDOWN
        .compare_exchange(remaining, remaining - 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
        || remaining > 1
    {
        return;
    }
    let view = LIVE_VIEW.load(Ordering::SeqCst);
    if view == 0 {
        return;
    }
    let overflow = unsafe { er_game_base::mem::safe_read_i32(view + TEXT_OVERFLOW_OFFSET) };
    let scrolls = unsafe { er_game_base::mem::safe_read_u8(view + TEXT_NEEDS_SCROLL_OFFSET) };
    // The stored value is `textWidth - fieldWidth`; an empty string reconstructs to 0.
    let text_width = overflow.map(|overflow| overflow + NOTICE_FIELD_WIDTH_PX);
    match text_width {
        Some(width) if width > 0 => {
            let drawn = MEASURED_DRAWN.fetch_add(1, Ordering::SeqCst) + 1;
            if drawn == 1 {
                crate::standalone_log(format_args!(
                    "announce: the game measured the notice text at {width}px \
                     (overflow={overflow:?} against a {NOTICE_FIELD_WIDTH_PX}px field, \
                     needs_scroll={scrolls:?}) -- it read glyphs out of our own buffer, which is \
                     the proof a SHOWN counter could never give"
                ));
            }
        }
        other => {
            MEASURED_EMPTY.fetch_add(1, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "announce: BLANK BANNER -- the notice was placed but the game measured its text at \
                 {other:?}px (overflow={overflow:?} against a {NOTICE_FIELD_WIDTH_PX}px field, \
                 needs_scroll={scrolls:?}). The surface is drawing an empty line. The text pointer \
                 at AnnounceMessage+{MSG_TEXT_POINTER_OFFSET:#x} is not reaching the text widget; \
                 do NOT treat the SHOWN tally as success"
            ));
        }
    }
}

#[cfg(not(windows))]
pub fn poll_measurement() {}

/// Announcements displayed, and attempts refused before display.
#[cfg(windows)]
#[must_use]
pub fn tally() -> (usize, usize) {
    (
        SHOWN.load(Ordering::SeqCst),
        REFUSALS.load(Ordering::SeqCst),
    )
}

#[cfg(not(windows))]
#[must_use]
pub fn tally() -> (usize, usize) {
    (0, 0)
}

/// How many times a refusal in [`verified_fn`] may be logged; `install` retries every tick.
#[cfg(windows)]
const REFUSAL_LOG_LIMIT: usize = 2;
#[cfg(windows)]
static REFUSAL_LOGS: AtomicUsize = AtomicUsize::new(0);

/// Resolve a game function through `resolve_detour_address` (build and detour allowlist), then
/// confirm its opening bytes at the resolved address, logging either refusal.
#[cfg(windows)]
fn verified_fn(rva: usize, prologue: &[u8], what: &str) -> Option<usize> {
    let say = || REFUSAL_LOGS.fetch_add(1, Ordering::SeqCst) < REFUSAL_LOG_LIMIT;
    let base = er_game_base::mem::game_module_base().ok()?;
    let Some(address) = er_game_base::game_build::resolve_detour_address(base + rva, what) else {
        if say() {
            crate::standalone_log(format_args!(
                "announce: {what} (2.7.2.0 rva {rva:#x}) has no detour-safe address for {} -- the \
                 view-capture hook is NOT installed on this build",
                er_game_base::game_build::describe_build()
            ));
        }
        return None;
    };
    for (index, expected) in prologue.iter().enumerate() {
        if unsafe { er_game_base::mem::safe_read_u8(address + index) }? != *expected {
            if say() {
                crate::standalone_log(format_args!(
                    "announce: {what} resolved to {address:#x} but byte +{index:#x} is not \
                     {expected:#04x} -- refusing to hook code that is not the function we measured"
                ));
            }
            return None;
        }
    }
    Some(base + rva)
}

/// Learn the live view and get out of the way; the message is written later from the rejection
/// path, on the same game thread.
///
/// `Update(this /*rcx*/, float deltaSeconds /*xmm1*/)`, read from the 1.16.2 image: `0x1408c47ce`
/// is `movaps xmm6, xmm1` before any write to it, `0x1408c485f` passes it back out with
/// `movaps xmm1, xmm6`; single precision (`movss [rsp+0x30], xmm1` at `0x140745a08`, `subss xmm1,
/// xmm6` at `0x1408c4a43`); `rdx`, `r8`, `r9` are written before any read and `[rsp+0x48]` spills
/// `rdi`. The union dispatcher forwards integer registers only, so this is a bare
/// [`er_hook::MhHook`] with a typed detour.
#[cfg(windows)]
unsafe extern "system" fn update_hook(view: usize, delta_seconds: f32) {
    if view != 0 {
        LIVE_VIEW.store(view, Ordering::SeqCst);
    }
    let orig = ORIG_UPDATE.load(Ordering::SeqCst);
    if orig == 0 {
        return;
    }
    let orig: unsafe extern "system" fn(usize, f32) =
        unsafe { core::mem::transmute::<usize, unsafe extern "system" fn(usize, f32)>(orig) };
    unsafe { orig(view, delta_seconds) };
}

/// Install the view-capture hook. Idempotent; retries until the menu system exists.
#[cfg(windows)]
pub fn install() -> bool {
    if HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return true;
    }
    let Some(address) = verified_fn(
        UPDATE_RVA,
        UPDATE_PROLOGUE,
        "CS::FeSystemAnnounceView::Update (UPDATE_RVA)",
    ) else {
        HOOK_INSTALLED.store(0, Ordering::SeqCst);
        return false;
    };
    // `MhHook::new` goes straight to `MH_CreateHook`, so MinHook is initialised here.
    match unsafe { er_hook::MH_Initialize() } {
        er_hook::MH_STATUS::MH_OK | er_hook::MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            crate::standalone_log(format_args!(
                "announce: MH_Initialize failed: {status:?} -- rejections will still work, only \
                 the on-screen notice is missing"
            ));
            HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return false;
        }
    }
    let hook = match unsafe {
        er_hook::MhHook::new(
            address as *mut core::ffi::c_void,
            update_hook as *mut core::ffi::c_void,
        )
    } {
        Ok(hook) => hook,
        Err(status) => {
            crate::standalone_log(format_args!(
                "announce: could not hook the announce view: {status:?} -- rejections will still \
                 work, only the on-screen notice is missing"
            ));
            HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return false;
        }
    };
    ORIG_UPDATE.store(hook.trampoline() as usize, Ordering::SeqCst);
    // SAFETY: the hook was created above; enabling is MinHook's own queued path.
    if unsafe { hook.queue_enable() }.is_err() {
        ORIG_UPDATE.store(0, Ordering::SeqCst);
        HOOK_INSTALLED.store(0, Ordering::SeqCst);
        return false;
    }
    // SAFETY: applies the queue this function just added to.
    match unsafe { er_hook::MH_ApplyQueued() } {
        er_hook::MH_STATUS::MH_OK => {
            // `MhHook` has no `Drop`; MinHook keeps the detour.
            crate::standalone_log(format_args!(
                "announce: watching CS::FeSystemAnnounceView::Update at {address:#x} to learn the \
                 live view -- this is the game's own auto-closing notice, not a dialog. Bare \
                 detour, not the union: argument 2 is a float in xmm1, which the union dispatcher \
                 neither receives nor forwards."
            ));
            true
        }
        status => {
            ORIG_UPDATE.store(0, Ordering::SeqCst);
            HOOK_INSTALLED.store(0, Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "announce: could not enable the announce-view detour: {status:?} -- rejections \
                 will still work, only the on-screen notice is missing"
            ));
            false
        }
    }
}

/// Put `text` on the announcement surface. Returns false when it could not be shown.
///
/// # Safety
///
/// Game thread, with the menu system up. Writes into the live view's embedded message, which is
/// exactly what `Update` does when it pops one.
#[cfg(windows)]
pub unsafe fn show(text: &str) -> bool {
    let view = LIVE_VIEW.load(Ordering::SeqCst);
    if view == 0 {
        // The view has not ticked yet.
        REFUSALS.fetch_add(1, Ordering::SeqCst);
        return false;
    }
    let mut units: Vec<u16> = text.encode_utf16().take(MAX_CHARS).collect();
    if units.is_empty() {
        REFUSALS.fetch_add(1, Ordering::SeqCst);
        return false;
    }
    // NUL-terminated: the display step gets a bare pointer with no length.
    units.push(0);
    // Leaked deliberately (see the module docs).
    let buffer: &'static [u16] = Box::leak(units.into_boxed_slice());

    let message = view + MSG_OFFSET;
    unsafe {
        // The pointer first, then is_active, so no frame finds an armed message with no string.
        ((message + MSG_TEXT_POINTER_OFFSET) as *mut usize).write(buffer.as_ptr() as usize);
        (message as *mut u8).write(1);
        ((view + PLAY_STATE_OFFSET) as *mut u8).write(PLAY_STATE_LOAD);
    }

    // Arm the read-back: placing a notice is not displaying one.
    MEASURE_COUNTDOWN.store(MEASURE_DELAY_FRAMES, Ordering::SeqCst);

    let count = SHOWN.fetch_add(1, Ordering::SeqCst) + 1;
    if count == 1 {
        crate::standalone_log(format_args!(
            "announce: first notice placed on the game's auto-closing surface (\"{text}\") -- view \
             {view:#x}. No dialog, no OK button; it expires on its own."
        ));
    }
    true
}

/// Host-build stub: there is no announce view to write to.
///
/// # Safety
/// Nothing to uphold; `unsafe` only to match the `cfg(windows)` twin.
#[cfg(not(windows))]
pub unsafe fn show(_text: &str) -> bool {
    false
}

#[cfg(not(windows))]
pub fn install() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The offsets come from the dump's own `FeSystemAnnounceView` definition.
    #[test]
    fn the_offsets_match_the_dumps_struct() {
        assert_eq!(MSG_OFFSET, 0x0b10, "AnnounceMessage inside the view");
        assert_eq!(MSG_TEXT_POINTER_OFFSET, 0x08, "the raw wchar_t* text field");
        assert_eq!(MSG_TEXT_OFFSET, 0x10, "DLString inside AnnounceMessage");
        assert_eq!(PLAY_STATE_OFFSET, 0x0b50, "announcePlayState");
        const {
            assert!(
                MSG_TEXT_POINTER_OFFSET + 8 <= MSG_TEXT_OFFSET,
                "the raw pointer must fit before the embedded string"
            )
        };
        // is_active sits at the message's offset 0; AnnounceMessage is 64 bytes.
        assert_eq!(
            PLAY_STATE_OFFSET,
            MSG_OFFSET + 0x40,
            "announcePlayState immediately follows the 64-byte AnnounceMessage"
        );
    }

    /// Both measurement fields are written by `Load` and live past `announcePlayState`.
    #[test]
    fn the_measurement_offsets_sit_after_the_play_state_and_do_not_overlap() {
        assert_eq!(TEXT_NEEDS_SCROLL_OFFSET, 0x0b5c);
        assert_eq!(TEXT_OVERFLOW_OFFSET, 0x0b64);
        const {
            assert!(
                PLAY_STATE_OFFSET < TEXT_NEEDS_SCROLL_OFFSET,
                "the play state is written before these are read"
            )
        };
        const {
            assert!(
                TEXT_NEEDS_SCROLL_OFFSET < TEXT_OVERFLOW_OFFSET,
                "the scroll flag must not overlap the width"
            )
        };
        // A same-frame read measures the previous notice.
        const {
            assert!(
                MEASURE_DELAY_FRAMES >= 2,
                "the Load case runs on a LATER frame than the one that arms it"
            )
        };
    }

    #[test]
    fn prologues_are_long_enough_to_discriminate() {
        assert!(UPDATE_PROLOGUE.len() >= 8);
    }

    /// `DLString::assign` on the embedded message drew a banner with no text (see module docs).
    #[test]
    fn the_text_never_goes_through_the_string_assign_path_again() {
        let source = include_str!("announce.rs");
        let product = source
            .split("#[cfg(test)]")
            .next()
            .expect("the product half of the file");
        let code: String = product
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for banned in ["DLSTRING_ASSIGN", "DlStringAssignFn", "assign("] {
            assert!(
                !code.contains(banned),
                "{banned}: assigning the embedded DLString is what produced an empty banner"
            );
        }
        assert!(
            code.contains("MSG_TEXT_POINTER_OFFSET"),
            "the text must be published through the raw pointer field"
        );
    }

    /// `showPopupMenu` blocks on an OK button and stalled the Seamless session.
    #[test]
    fn this_module_never_touches_the_modal_path() {
        // Product code only, non-comment lines only: the prose and this list name the tokens.
        let source = include_str!("announce.rs");
        let product = source
            .split("#[cfg(test)]")
            .next()
            .expect("the product half of the file");
        let code: String = product
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        // `showPopupMenu` is 2.7.2.0 `0x1405f7180` (1.16.2 `0x1405f5e80`): same body, and its
        // `CSMenuMan` load lands on the native global `0x143d72840`.
        for banned in [
            "SHOW_POPUP_MENU",
            "showPopupMenu",
            "0x5f_7180",
            "0x5f7180",
            "0x5f_5e80",
            "0x5f5e80",
        ] {
            assert!(
                !code.contains(banned),
                "{banned}: the modal is the bug this module replaces"
            );
        }
    }

    #[test]
    fn the_length_cap_is_sane_for_a_scrolling_line() {
        const {
            assert!(
                MAX_CHARS >= 40,
                "must fit 'Rejected (elsewhere)\nm60_42_36_00'"
            )
        };
        const { assert!(MAX_CHARS <= 200, "a message this long would scroll forever") };
    }
}
