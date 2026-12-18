#[allow(unused_imports)]
use super::*;

// === Stats-panel native text =====================================================================
// The character's attributes as text on the ProfileSelect rows, in the game's own font. The 05_010
// GFX edit (`er_gfx::title_05_010`) removes the 128px face box and adds an `ErStats` DefineEditText
// to the row template. The DLL hooks the row-populate template `FUN_1408758d0` (the only writer of
// PlayerName/Level/Location/PlayTime) and, before the original runs (it destroys the row proxy at
// its end), resolves the row's `ErStats` child (assignComponentWithName) and pushes the line through
// the native SetText wrapper, which renders it with the field's `MenuFont_01`.
// (RE: bd profileselect-native-settext-RE-2026-07-04 + Ghidra dump FUN_1408758d0/FUN_14074c630. The
// FMG-static populate pass calls the SetText core directly, so wrapper-level SetText routing cannot
// reach a field the row-populate never writes.)
//
// The `_RVA` constants in this file are 2.7.2.0 rvas. `FUN_<addr>` names in the RE notes are 1.16.2
// (or, where they say "dump", the 1.16.1 Ghidra dump) unless a note says 2.7.2.0.
#[cfg(feature = "quit-rows")]
/// `CS::CSScaleformValue::~CSScaleformValue` (2.7.2.0 0xd82cf0). fastcall(rcx=CSScaleformValue*). Releases the
/// GFx::Value handle a resolved child proxy holds; the stats push calls it exactly like the native
/// row-populate does after each field.
pub(crate) const CSSCALEFORMVALUE_DTOR_RVA: usize = er_game_base::rva::CSSCALEFORMVALUE_DTOR_RVA;
/// SceneObjProxy layout (Ghidra dump structures + `ComponentProxy::ComponentProxy`, dump
/// 0x1407331b0): +0x00 vfptr, +0x08/+0x10/+0x18 an intrusive component-link node (ctor sets all
/// three to `self`; the resolve links the live component in), +0x20 context, +0x28 the embedded
/// `CSScaleformValue` (0x38 bytes: vfptr + GFx::Value). +0x8 is the component slot the SetText
/// wrapper reads (`rcx = *(proxy+0x8)`) and virtual-calls (`vt+0x8` GetValue). Native row-populate
/// `FUN_1408758d0` passes `&proxy->field_0x8` to `FUN_14074a0f0` and destroys
/// `&proxy.scaleformValue` (+0x28) afterward.
pub(crate) const SCENE_OBJ_PROXY_COMPONENT_SLOT_OFFSET: usize = 0x8;
/// Vtable slot the SetText wrapper dispatches on the linked component (`call *0x8(vt)` at
/// deobf 0x74a00f) -- the GetValue accessor returning the GFx::Value*. The 7e7 guard validates the
/// function pointer in this slot before allowing the wrapper's unvalidated dispatch to run.
pub(crate) const COMPONENT_GET_VALUE_VTABLE_SLOT_OFFSET: usize = 0x8;
/// Offset of the embedded `CSScaleformValue` inside a SceneObjProxy -- the
/// `CSSCALEFORMVALUE_DTOR_RVA` target after an `assignComponentWithName` resolve (the ctor builds
/// it on both the empty-name and named paths). Destroying +0x8 instead stamps a vtable over the
/// component-link node and "releases" whatever `proxy+0x20` holds (use-after-free).
pub(crate) const SCENE_OBJ_PROXY_EMBEDDED_VALUE_OFFSET: usize = 0x28;
#[cfg(feature = "quit-rows")]
/// Stack size for an out SceneObjProxy passed to `assignComponentWithName`. The native row-populate
/// reserves 0x70 bytes; the binder fully constructs the out proxy without reading it, so a zeroed
/// buffer with headroom is safe.
pub(crate) const SCENE_OBJ_PROXY_STACK_BYTES: usize = 0x80;
/// GFx text object pointer inside the `GFx::Value` handle reached from a `CSScaleformValue` object
/// value. Native text helpers (`FUN_140d841b0`/`FUN_140d84220`/`FUN_140d84340`) use
/// `*(value.value + 0x88)` and require its virtual type tag to be 4 before touching the text doc.
pub(crate) const GFX_VALUE_TEXT_OBJECT_OFFSET: usize = 0x88;
/// Text object vtable slot returning its runtime type tag; 4 means TextField/text object for the
/// direct native text helpers above.
pub(crate) const GFX_TEXT_OBJECT_KIND_VTABLE_SLOT: usize = 0x290;
pub(crate) const GFX_TEXT_OBJECT_KIND_TEXT_FIELD: i32 = 4;
/// Text object slot holding the backing text document pointer (`text_object[0x1c]`).
pub(crate) const GFX_TEXT_OBJECT_TEXT_DOC_OFFSET: usize = 0xe0;
/// Backing text document bounds consumed by the native reflow routine. `+0xb0..+0xbc` are the source
/// x_min/y_min/x_max/y_max; `+0x80..+0x8c` are recomputed visible/layout bounds.
pub(crate) const GFX_TEXT_DOC_SOURCE_LEFT_OFFSET: usize = 0xb0;
pub(crate) const GFX_TEXT_DOC_SOURCE_RIGHT_OFFSET: usize = 0xb8;
pub(crate) const GFX_TEXT_DOC_LAYOUT_LEFT_OFFSET: usize = 0x80;
pub(crate) const GFX_TEXT_DOC_LAYOUT_RIGHT_OFFSET: usize = 0x88;
/// Text document layout output written by `GFx::TextField` reflow (2.7.2.0 `FUN_14114f470`) after
/// walking the live line/glyph records; `layout_record_count` is the vector count it iterates. A
/// shortened rendered name (`Madd` vs `Maddened Bean`) shows here even when SetText accepted the
/// full text.
pub(crate) const GFX_TEXT_DOC_LAYOUT_RECORD_COUNT_OFFSET: usize = 0x58;
pub(crate) const GFX_TEXT_DOC_CONTENT_WIDTH_OFFSET: usize = 0xc0;
pub(crate) const GFX_TEXT_DOC_CONTENT_HEIGHT_OFFSET: usize = 0xc4;
/// `GFx::TextField`/text document reflow routine. It recomputes layout bounds from the source bounds,
/// refreshes wrapping/alignment, updates scroll range, and invalidates the backing render state.
pub(crate) const GFX_TEXT_DOC_REFLOW_RVA: usize = 0x114f470;
/// Count of native `PlayerName` SetText attempts made from the per-slot save-name cache.
pub(crate) use er_telemetry_core::counters::PROFILE_PLAYER_NAME_PUSH_ATTEMPTS;
/// Count of rejected native `PlayerName` SetText pushes.
pub(crate) use er_telemetry_core::counters::PROFILE_PLAYER_NAME_PUSH_FAILURES;
/// Count of successful native `PlayerName` SetText pushes.
pub(crate) use er_telemetry_core::counters::PROFILE_PLAYER_NAME_SETTEXT_SUBS;
/// Count of slot names decoded from the live `.sl2` cache.
pub(crate) use er_telemetry_core::counters::PROFILE_SLOT_NAMES_DECODED;
/// Count of push attempts that failed (field missing -- e.g. GFX edit not served -- or SetText
/// rejected the value) (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_PUSH_FAILURES;
/// Re-entrancy guard for the row-populate hook's `ErStats` push (its resolve re-enters the named-child
/// binder hook): skip the push block while set.
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_PUSH_IN_PROGRESS;
/// Last stale component pointer observed by the fail-closed guard.
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_PUSH_STALE_LAST_COMP;
/// Last stale component's vtable pointer observed by the fail-closed guard.
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_PUSH_STALE_LAST_VT;
/// Count of pushes skipped fail-closed because the resolved component at proxy+0x8 was not a live
/// image-vtabled object (a stale vtable crashes the SetText wrapper's unvalidated `call *0x8(vt)`)
/// (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_PUSH_STALE_SKIPS;
/// Count of row populates observed (PlayerName trigger fired) while the stats panel is on (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_ROW_POPULATES;
/// Count of successful ErStats pushes (assign resolved an editable field and SetText accepted) (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_SETTEXT_SUBS;
/// Row-populate template (2.7.2.0 `FUN_140876c80`).
/// `longlong(rowModel* rcx, SceneObjProxy* rdx, undefined8 r8, undefined8 r9)`. The only writer of
/// the per-row PlayerName/Level/Location/PlayTime fields, called once per visible ProfileSelect row.
/// Hooked at entry because the original destroys the row proxy's embedded `CSScaleformValue` at
/// its end.
pub(crate) const PROFILE_ROW_POPULATE_RVA: usize =
    er_quit_menu_core::profile_row_chrome::PROFILE_ROW_POPULATE_RVA;
/// Row-model builder (2.7.2.0 `FUN_140876760(rowModel, int slot)`) -- the only reader of a slot's
/// `ProfileSummary` record on the way to a row.
///
/// It resolves the record (`FUN_140261b80(summary, slot)`), pulls the level from `record[0x24]`, the
/// play time from `record[0x28]` and the **PlaceName id from `record[0x34]`**, then hands all three
/// to the field filler `FUN_1408759e0`, which turns the place id into the row model's `+0x90`
/// `Location` MenuString via `FUN_1407611c0` = `MsgRepository::GetAndFormat(id, "PlaceName", "PN")`.
///
/// So the record is lent its corrected place name here, not at [`PROFILE_ROW_POPULATE_RVA`]: by
/// then `Location` is already formatted and the record is no longer read.
///
/// Byte-verified against `eldenring-deobf-1.17.2.bin`: `40 55 56 57 48 81 ec 90 00 00 00`, the same
/// prologue the 1.16.2 function had.
pub(crate) const PROFILE_ROW_MODEL_BUILD_RVA: usize = 0x876760;
/// Title/load-current-character row builder `FUN_140951220`: builds a transient current-player
/// `MenuSaveDataSummary` on its own stack, then calls [`PROFILE_ROW_POPULATE_RVA`] to fill
/// PlayerName/Level/Location/PlayTime/Icon_0. Hooked after the original to push `ErCharStats` on
/// the same row proxy for the title Load Game view.
///
/// The body ends `pSVar3 = SceneObjProxy(&local_188, param_2); FUN_1408757e0(local_128, pSVar3);
/// FUN_140875030(local_128);` (1.16.2), an ordinary call, so the entry hook on the row-populate
/// (2.7.2.0 0x876c80) sees this row too.
///
/// `FUN_1408753f0` builds that transient summary as `FUN_1408759e0(summary, 0, &name, pgd->level)`
/// -- slot index 0 with the live player's level. A row with `rowModel + 0x8 == 0` may be this
/// current-player row rather than save slot 0, so read per-row values off the row model, not a
/// slot-indexed cache.
pub(crate) const PROFILE_CURRENT_ROW_POPULATE_RVA: usize =
    er_quit_menu_core::profile_row_chrome::PROFILE_CURRENT_ROW_POPULATE_RVA;
pub(crate) use er_loading_portrait_core::profile_row_model::PROFILE_ROW_MODEL_SLOT_08_OFFSET;

// === per-slot info fields on a ProfileSelect row ================================================
// What produces "Level 0" and "0:00:00" on a row, and why zeroing the staged record cannot blank
// them (static RE of the 1.16.2 dump; row template = sprite 76 of `05_010_profileselect.gfx`):
//   * `StaticText_110502` -- the "Level" caption, an engine-populated static field. The named-child
//     binder hands every child's name to the FMG static-text pass `FUN_14074c540`, which matches the
//     `StaticText_` prefix from the table at `PTR_s_StaticText__142a94aa0`, `atoi`s the trailing id
//     (110502) and calls the SetText core `FUN_140d842a0` directly. The row-populate never writes
//     it, so it is written once per bind and survives row-clip reuse.
//   * `Level` -- the level value. `FUN_140749ed0(&proxy->comp, *(u32*)(rowModel + 0x88))`, which
//     `DLTX::DLString::FormatW(L"%d")`s the int and SetTexts the digits. No int formats to nothing,
//     so a zeroed (or NULL, `FUN_140875790`) record still renders "0".
//   * `PlayTime` -- `FUN_14074a000(&proxy->comp, playtime)`, the string being the row model's own
//     `CS::MenuSaveDataSummary` playtime (+0xc8 literal, else the DLString at +0xd0), formatted from
//     seconds by `FUN_140875be0` inside the row-model builder `FUN_1408759e0`.
// Level fields: neither can be emptied through the record, and a post-populate re-resolve is
// impossible (the named-child ctor 2.7.2.0 0x14074bac0 resolves out of the parent proxy's embedded
// value at +0x28, which the populate destroys). So a browse row hides them per row through the
// game's visibility wrapper (`TITLE_PRESS_START_SET_VISIBLE_RVA`), which restores exactly.
// Location/PlayTime: both strings come from the row model. A browse save-file row stages its
// timestamp into `Location` (top-right, beside PlayerName) and hides the bottom `PlayTime`.
/// Offset of the row model's level word -- the exact `u32` the native `Level` field formats
/// (`FUN_140749ed0(&proxy->comp, *(u32*)(rowModel + 0x88))`). Read here rather than from a
/// slot-indexed cache because the current-player row is built as slot 0 (see
/// [`PROFILE_CURRENT_ROW_POPULATE_RVA`]).
pub(crate) const PROFILE_ROW_MODEL_LEVEL_88_OFFSET: usize = 0x88;
pub(crate) const PROFILE_ROW_CURRENT_PATH_FIELD_NAME: &str =
    er_gfx::title_05_010::CURRENT_PATH_FIELD_NAME_NUL;
/// Offset of the row model's `PlayTime` `CS::MenuString` inside `CS::MenuSaveDataSummary`. The
/// struct is `{ wchar_t* rawString; DLString<wchar_t> dLString; }` (Ghidra `CS::MenuString`, 0x38
/// bytes); every reader (the row-populate `FUN_1408757e0`, the FMG static pass `FUN_14074c540`)
/// takes `rawString` when non-NULL, else the DLString's buffer. Pointing `rawString` at our UTF-16
/// for one native populate makes `FUN_14074a000` write our text; `~MenuString` (0x1401bcc60) frees
/// only the DLString, and the displaced pointer is restored when the populate returns.
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const PROFILE_ROW_MODEL_PLAY_TIME_MENUSTRING_C8_OFFSET: usize = 0xc8;
/// Count of rows whose `PlayTime` was replaced with the file's last-saved timestamp (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_LAST_SAVED_ROWS;
/// Count of rows where the last-saved text could not be staged into the row model (the model field
/// was unreadable), so the row kept the native playtime string (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_LAST_SAVED_STAGE_FAILURES;
/// `GFx::Value::VT_Undefined` / `VT_Null` -- what a named-child resolve leaves in the out proxy when
/// the movie has no child by that name.
///
/// The only observable difference between a hit and a miss. `SceneObjProxy::assignComponentWithName`
/// (2.7.2.0 `0x14074b5f0`) always returns a constructed out proxy: the named-child ctor (2.7.2.0
/// `0x14074bac0`) runs `ComponentProxy::ComponentProxy`, which sets the component slot at +0x8 to
/// the proxy itself, then asks `FUN_140d7f9d0` for the member. On a miss the lookup writes an
/// undefined `GFx::Value` and the self-link stands, so a test on the component pointer says
/// "resolved" for every name. (Measured live: 5 non-display resolves per populate on the System>Quit
/// summary, the five fields this mod injects into `05_010_ProfileSelect` that
/// `02_040_OptionSetting` lacks.)
pub(crate) const GFX_VALUE_TYPE_UNDEFINED: usize = 0;
pub(crate) const GFX_VALUE_TYPE_NULL: usize = 1;
/// True when a named-child resolve actually found a child (as opposed to leaving the out proxy's
/// value undefined).
pub(crate) fn gfx_value_type_is_resolved(datatype: usize) -> bool {
    datatype != GFX_VALUE_TYPE_UNDEFINED && datatype != GFX_VALUE_TYPE_NULL
}
/// Offset of the GFx value's type word inside a `CSScaleformValue` (the `lVar+0x20` every setter
/// guards on: `CSScaleformValue` = vfptr + `GFx::Value`, whose `dataType` lands at +0x20).
pub(crate) const CSSCALEFORMVALUE_DATATYPE_20_OFFSET: usize = 0x20;
/// MSVC's `_purecall` (2.7.2.0 `0x142520430`) and the handler it jumps to, `purecall_crash_handler`
/// (2.7.2.0 `0x140c91c80` = `xor eax,eax; mov dword [rax], 0xdead; ret`) -- a deliberate write to NULL.
///
/// A destructed object's vtable describes an abstract base whose slots are `_purecall`, which lies
/// inside the game image, so an "is the target in the image" liveness check passes and the call
/// crashes (1.16.2: `access-violation rva=0xc90082 access=1 fault_addr=0x0`, backtrace
/// `eldenring.exe+0x251c4b4` -> `+0x251c480` -> our DLL). Ruling out these two targets turns that
/// into an error string.
pub(crate) const PURECALL_RVA: usize = er_game_base::rva::PURECALL_RVA;
pub(crate) const PURECALL_CRASH_HANDLER_RVA: usize = er_game_base::rva::PURECALL_CRASH_HANDLER_RVA;

/// True when an about-to-be-called vtable slot is the pure-virtual trap, i.e. the object behind it
/// has been destructed. Check this before every indirect call through a resolved component.
///
/// A target of 0 matches neither: `game_data_addr` answers 0 on a build other than 2.7.2.0.
pub(crate) fn dispatch_target_is_purecall(target: usize, base: usize) -> bool {
    if target == 0 {
        return false;
    }
    let purecall = er_game_base::mem::game_data_addr(base, PURECALL_RVA, "PURECALL_RVA");
    let crash_handler = er_game_base::mem::game_data_addr(
        base,
        PURECALL_CRASH_HANDLER_RVA,
        "PURECALL_CRASH_HANDLER_RVA",
    );
    target == purecall || target == crash_handler
}
/// Count of summary populates handed back to the game untouched because the row is not ours (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_FOREIGN_SUMMARY_ROWS;
/// Count of summary populates on our own edited ProfileSelect row template (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_OWN_SUMMARY_ROWS;
/// Count of rows with no character on which the hide was driven for at least one of the three
/// fields; `_NON_DISPLAY` says whether it took effect (oracle). Also arms the symmetric re-show, so
/// the vanilla path is untouched until it is non-zero.
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_SLOT_INFO_HIDDEN_ROWS;
/// Last GFx value type observed by the visibility path (diagnostic companion to the counter above).
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_SLOT_INFO_LAST_DATATYPE;
/// Count of per-field visibility calls whose resolved value was not a display object, i.e. calls the
/// native setter ignored (oracle). Non-zero means this lever does not reach that field.
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_SLOT_INFO_NON_DISPLAY;
/// Count of rows the re-show was driven on (oracle). Row clips are reused across rows and across
/// windows, so every row that keeps its slot info re-asserts visibility.
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_SLOT_INFO_SHOWN_ROWS;
/// Count of per-field visibility calls skipped fail-closed: the child did not resolve, or the out
/// proxy did not carry the game's own `CS::SceneObjProxy` vtable (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_SLOT_INFO_VIS_SKIPS;
/// Count of text pushes refused because the movie has no child by that name (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_STATS_PUSH_MISSING_FIELD;
pub(crate) static PROFILE_ROW_POPULATE_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
/// Trampoline for [`PROFILE_ROW_MODEL_BUILD_RVA`], and its one-shot install latch.
pub(crate) static PROFILE_ROW_MODEL_BUILD_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) static PROFILE_ROW_MODEL_BUILD_INSTALLED: AtomicUsize = AtomicUsize::new(0);
/// Rows whose record was lent a corrected `PlaceName` id by the builder hook (oracle).
pub(crate) static PROFILE_ROW_PLACE_NAME_REPAIRS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static PROFILE_CURRENT_ROW_POPULATE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::PROFILE_ROW_POPULATE_INSTALLED;
/// `PlayerGameData::GetName`-style native getter used by System/Quit and the current ProfileSelect
/// summary builder (2.7.2.0 `FUN_14025f8f0`). Static RE of the 1.16.2 function: it reads the
/// word-checked string at `PlayerGameData + 0x8e8`, which can hold the shortened display name
/// (`Madd`) even while the raw PGD name at `+0x9c` is the full save name (`Maddened Bean`). The
/// product UI wants the save name, so the hook below overrides only the main loaded player's getter
/// result with the raw PGD name.
pub(crate) const PLAYER_GAME_DATA_NAME_GETTER_RVA: usize = 0x25f8f0;
pub(crate) static PLAYER_GAME_DATA_NAME_GETTER_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) static PLAYER_GAME_DATA_NAME_GETTER_INSTALLED: AtomicUsize = AtomicUsize::new(0);
/// Someone has already attempted `install_profile_row_populate_hook` -- claimed with a `swap`
/// before any work, like [`TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_CLAIMED`].
///
/// `install_title_visual_startup_hooks` calls the installer synchronously (so the name getter is
/// live before the first row populate) and again from the thread it spawns; only sequencing keeps
/// the two from racing. The per-hook `_INSTALLED` latches cannot replace this: each is stored only
/// after its own `MH_ApplyQueued` succeeds (a check-then-act window) and answers "is this hook
/// live", while the claim answers "has anyone tried", true even when the try failed.
///
/// A claim rather than a retry latch because every failure inside the installer is permanent:
/// `MH_ERROR_ALREADY_CREATED`, a refused address (`MhHook::new` refuses a target outside the 2.7.2.0
/// detour allowlist or on another build), and `MH_Initialize` failing other than
/// `ALREADY_INITIALIZED`. `game_rva_for_hook` is `GetModuleHandleA(NULL)` plus an add and cannot fail.
pub(crate) static PROFILE_ROW_POPULATE_CLAIMED: AtomicUsize = AtomicUsize::new(0);
pub(crate) static PLAYER_GAME_DATA_NAME_GETTER_OVERRIDE_LOGGED: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "quit-rows")]
/// Count of per-slot cache drops on a save swap (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_SLOT_CACHE_INVALIDATIONS;
#[cfg(feature = "quit-rows")]
/// Count of per-slot cache refills from picker-held bytes (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_SLOT_CACHE_PREVIEW_RELOADS;
/// Per-slot stats cache state (oracle): 0 = not attempted, 1 = loaded (`.sl2` read + parsed), 2 =
/// load failed (save unreadable/too small) -- the hook then falls back to the loaded character.
pub(crate) use er_telemetry_core::counters::PROFILE_SLOT_STATS_CACHE_STATE;
/// Count of save slots that decoded to a real character in the per-slot stats cache (oracle).
pub(crate) use er_telemetry_core::counters::PROFILE_SLOT_STATS_DECODED;
/// Bitmask of save slots the per-slot cache named but could not decode stats for (oracle): the
/// exact rows that will render a header with an empty attribute line and no `WL`. Non-zero is bad.
pub(crate) use er_telemetry_core::counters::PROFILE_SLOT_STATS_NAMED_WITHOUT_STATS_MASK;
pub(crate) use er_telemetry_core::counters::TITLE_PRESS_START_BIND_HITS;
pub(crate) static TITLE_PRESS_START_BIND_LAST_PARENT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_PRESS_START_BIND_LAST_OUT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_PRESS_START_BIND_LAST_NAME: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_PRESS_START_BIND_LAST_CONTEXT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::TITLE_PRESS_START_BIND_HIDE_CALLS;
pub(crate) use er_telemetry_core::counters::TITLE_PRESS_START_GFX_HIDE_CALLS;
pub(crate) use er_title_flow::TITLE_LOGO_BACK_VIEW_PARTS_AA8_OFFSET;
pub(crate) use er_title_flow::TITLE_LOGO_BACK_VIEW_PARTS_NAME;
pub(crate) use er_title_flow::TITLE_LOGO_RESOURCE_NAME;
/// `TitleBackViewParts` embeds its `SceneObjProxy` at `this+0x70`; the GFx/ScaleformValue handle
/// used by the native label/frame helpers is the proxy field at `this+0x88` (`SceneObjProxy+0x18`).
pub(crate) const TITLE_LOGO_GFX_VALUE_88_OFFSET: usize = 0x88;
/// Current-frame reader for the resolved Scaleform value (2.7.2.0 `FUN_140d85a10`). Static FFDec
/// XML for `05_001_title_logo.gfx` shows root depth 3 is the
/// visible logo surface and maps frames to alpha: FadeIn 2..60, TextFadeIn 60, TextFadeOut 93,
/// Title_TopMenu 112, FadeOut 113..133.
pub(crate) const TITLE_LOGO_GFX_CURRENT_FRAME_RVA: usize = 0xd85a10;
pub(crate) const TITLE_LOGO_GFX_UNKNOWN_FRAME: i32 = -1;
pub(crate) const TITLE_LOGO_GFX_UNKNOWN_ALPHA: i32 = -1;
pub(crate) const TITLE_LOGO_GFX_FULL_ALPHA: i32 = 256;
pub(crate) const TITLE_LOGO_GFX_ROOT_DEPTH: usize = 3;
pub(crate) const TITLE_LOGO_GFX_ROOT_SPRITE_CHAR: usize = 7;
pub(crate) const TITLE_LOGO_GFX_MAIN_ASSET_CHAR: usize = 4;
pub(crate) const TITLE_LOGO_GFX_MAIN_ASSET_NAME: &str = "MENU_Title_EldenRing_01";
/// `CS::TitleBackViewParts::SetVisible` (2.7.2.0 0x1409a7910, `add rcx,0x70; jmp 0x140734640`)
/// calls the generic `SceneObjProxy` visible setter on the embedded proxy at `this+0x70`.
/// `TitleTopDialog` calls it with `1` in the start-login path ([`TITLE_TOP_START_LOGIN_RVA`]).
pub(crate) const TITLE_LOGO_BACK_VIEW_PARTS_CTOR_RVA: usize = 0x9a77d0;
pub(crate) use er_title_flow::TITLE_LOGO_BACK_VIEW_PARTS_SET_VISIBLE_RVA;
/// TitleTopDialog start-login/native accept path (2.7.2.0 0x1409b4600). It calls
/// `TitleBackViewParts::SetVisible(1)` on dialog+0xaa8 before native login/save-load setup; hiding
/// the logo after the original is the earliest TitleTopDialog-owned point on the zero-input
/// Continue path.
pub(crate) const TITLE_TOP_START_LOGIN_RVA: usize = 0x9b4600;
pub(crate) const TITLE_TOP_START_LOGIN_HIDE_NOT_INSTALLED: usize = 0;
pub(crate) const TITLE_TOP_START_LOGIN_HIDE_INSTALLED_YES: usize = 1;
pub(crate) static TITLE_TOP_START_LOGIN_HIDE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) static TITLE_TOP_START_LOGIN_HIDE_INSTALLED: AtomicUsize =
    AtomicUsize::new(TITLE_TOP_START_LOGIN_HIDE_NOT_INSTALLED);
pub(crate) static TITLE_LOGO_SET_VISIBLE_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::TITLE_LOGO_SET_VISIBLE_INSTALLED;
pub(crate) static TITLE_LOGO_CTOR_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::TITLE_LOGO_CTOR_INSTALLED;
pub(crate) use er_telemetry_core::counters::TITLE_LOGO_GFX_HIDE_CALLS;
pub(crate) use er_title_flow::TITLE_LOGO_GFX_HIDE_LAST_CALLER_PHASE;
pub(crate) use er_title_flow::TITLE_LOGO_GFX_HIDE_LAST_DIALOG;
pub(crate) use er_title_flow::TITLE_LOGO_GFX_HIDE_LAST_LOGO;
pub(crate) static TITLE_LOGO_GFX_HIDE_LAST_REQUESTED_VISIBLE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
/// Passive observer for `CSScaleformSystem::AcquireMenuResource` (2.7.2.0 `0x140d7bad0`), from the
/// Ghidra dump: `resource = f(CSScaleformSystem* this, CSScaleformLoadInfo* loadParams, u8 flags)`,
/// `loadParams+0x8` = the UTF-16 resource filename/key. Observe-only.
pub(crate) const TITLE_MENU_RESOURCE_ACQUIRE_RVA: usize = 0xd7bad0;
pub(crate) static TITLE_MENU_RESOURCE_ACQUIRE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::TITLE_MENU_RESOURCE_ACQUIRE_HITS;
pub(crate) use er_telemetry_core::counters::TITLE_MENU_RESOURCE_ACQUIRE_INSTALLED;
pub(crate) use er_telemetry_core::counters::TITLE_MENU_RESOURCE_ACQUIRE_LOGO_HITS;
pub(crate) static TITLE_MENU_RESOURCE_ACQUIRE_LAST_THIS: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_MENU_RESOURCE_ACQUIRE_LAST_LOAD_PARAMS: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_MENU_RESOURCE_ACQUIRE_LAST_FILENAME_PTR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::TITLE_MENU_RESOURCE_ACQUIRE_LAST_PARAM3;
pub(crate) static TITLE_MENU_RESOURCE_ACQUIRE_LAST_RET: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_MENU_RESOURCE_ACQUIRE_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
/// Scaleform LoaderImpl file-open wrapper (2.7.2.0 `0x1411d22e0`).
/// Signature: `file = f(loader_impl, char* url, flags)`, calls FileOpener vtable +0x18.
pub(crate) const TITLE_SCALEFORM_FILE_OPEN_RVA: usize =
    er_game_base::rva::TITLE_SCALEFORM_FILE_OPEN_RVA;
pub(crate) static TITLE_SCALEFORM_FILE_OPEN_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::TITLE_SCALEFORM_FILE_OPEN_HITS;
pub(crate) use er_telemetry_core::counters::TITLE_SCALEFORM_FILE_OPEN_INSTALLED;
pub(crate) use er_telemetry_core::counters::TITLE_SCALEFORM_FILE_OPEN_LOGO_HITS;
pub(crate) static TITLE_SCALEFORM_FILE_OPEN_LAST_LOADER: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_FILE_OPEN_LAST_URL_PTR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::TITLE_SCALEFORM_FILE_OPEN_LAST_FLAGS;
pub(crate) static TITLE_SCALEFORM_FILE_OPEN_LAST_RET: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_FILE_OPEN_LAST_RET_VTABLE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_FILE_OPEN_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
/// Scaleform MemoryFile layout and helpers.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SCALEFORM_MEMORY_GLOBAL_RVA: usize = 0x459a2f0;
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SCALEFORM_DLSTRING_CHAR_COPY_RVA: usize = 0x1144420;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SCALEFORM_MEMORY_FILE_SIZE: usize = 0x30;
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const SCALEFORM_MEMORY_FILE_REFCOUNT_OFFSET: usize = 0x8;
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const SCALEFORM_MEMORY_FILE_NAME_OFFSET: usize = 0x10;
pub(crate) const SCALEFORM_MEMORY_FILE_CURSOR_OFFSET: usize = 0x24;
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const SCALEFORM_MEMORY_FILE_VALID_OFFSET: usize = 0x28;

/// Wwise post-event core (`AK::SoundEngine::PostEvent` shared numeric-id backend):
/// 2.7.2.0 `0x14223e060`. Hooked to record the sound events the engine submits.
pub(crate) const SOUND_POST_EVENT_CORE_RVA: usize = 0x223e060;
pub(crate) static SOUND_POST_EVENT_CORE_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_CORE_INSTALLED;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_FIRST_ID;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_FIRST_MUTED_ID;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_FORWARDED_HITS;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_HITS;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_LAST_ID;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_LAST_MUTED_ID;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_LAST_PLAYING_ID;
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_MUTED_HITS;
pub(crate) static SOUND_POST_EVENT_LAST_GAME_OBJECT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) use er_telemetry_core::counters::SOUND_POST_EVENT_LAST_FLAGS;
pub(crate) static SOUND_POST_EVENT_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);

/// 05_010_ProfileSelect runtime edit armed (0/1, with the stats panel): the Scaleform file-open
/// hook reads the vanilla `05_010_profileselect.gfx` payload out of the native MemoryFile and
/// applies `er_gfx::title_05_010::stats_panel` -- 6 content-addressed tag edits, all-or-nothing,
/// fingerprint-verified (`crates/er-gfx/tests/profile_stats.rs`).
pub(crate) use er_telemetry_core::counters::PROFILE_05_010_RUNTIME_EDIT_ARMED;
/// 05_010 runtime-edit failures (unexpected vtable, unreadable payload, parse/edit/write error).
/// Every failure falls closed to the untouched native file (vanilla ProfileSelect rows).
pub(crate) use er_telemetry_core::counters::PROFILE_05_010_RUNTIME_EDIT_FAILURES;
/// Input provenance: 0 = unclassified, 1 = known vanilla, 2 = unknown input (the live repository
/// payload may carry trailing bytes after the root End tag, as observed for 05_000).
pub(crate) use er_telemetry_core::counters::PROFILE_05_010_RUNTIME_EDIT_INPUT_CLASS;
/// Observed native 05_010 payload length at first successful read (0 until then).
pub(crate) use er_telemetry_core::counters::PROFILE_05_010_RUNTIME_EDIT_INPUT_LEN;
/// Derived edited movie length (0 until derived).
pub(crate) use er_telemetry_core::counters::PROFILE_05_010_RUNTIME_EDIT_OUTPUT_LEN;
/// Whether the derived output matches the generated-asset fingerprint
/// (`er_gfx::title_05_010::EDITED_LEN` + `EDITED_FNV1A64`, the single source of truth): 0 = not derived
/// yet, 1 = byte-identical, 2 = clean all-or-nothing edit with a different fingerprint (expected after a
/// game update changes untouched tags).
pub(crate) use er_telemetry_core::counters::PROFILE_05_010_RUNTIME_EDIT_OUTPUT_VALIDATED;
/// Successful 05_010 runtime-edit serves (native MemoryFile data/len swapped to the derived movie).
pub(crate) use er_telemetry_core::counters::PROFILE_05_010_RUNTIME_EDIT_SERVES;

/// Scaleform GFx resource/movie constructor (2.7.2.0 `0x14116de70`).
/// Signature from dump: `resource = f(out_resource, loader_data, file_type, char* url, file_obj,
/// external_flag, heap_arg)`. After return, `resource+0x40` holds the movie-data pointer.
pub(crate) const TITLE_SCALEFORM_RESOURCE_CTOR_RVA: usize = 0x116de70;
pub(crate) static TITLE_SCALEFORM_RESOURCE_CTOR_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::TITLE_SCALEFORM_RESOURCE_CTOR_HITS;
pub(crate) use er_telemetry_core::counters::TITLE_SCALEFORM_RESOURCE_CTOR_INSTALLED;
pub(crate) use er_telemetry_core::counters::TITLE_SCALEFORM_RESOURCE_CTOR_LOGO_HITS;
pub(crate) static TITLE_SCALEFORM_RESOURCE_CTOR_LAST_OUT: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_RESOURCE_CTOR_LAST_URL_PTR: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_RESOURCE_CTOR_LAST_FILE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_RESOURCE_CTOR_LAST_RET: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_RESOURCE_CTOR_LAST_MOVIE_DATA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_SCALEFORM_RESOURCE_CTOR_LAST_CALLER_RVA: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
/// `CS::TitleBackViewParts::FadeIn` (2.7.2.0 0x1409a78f0) only calls the state transition helper on
/// `this+0x88` with `"FadeIn"`; suppressing it does not hide the visible logo.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const TITLE_LOGO_BACK_VIEW_PARTS_FADEIN_RVA: usize = 0x9a78f0;
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const TITLE_PRESS_START_NAME_RVA: usize = 0x2b2b670;
/// Diagnostic scan span [proxy .. proxy+0x40] when *(proxy) is not a SceneObjProxy.
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SCENE_PROXY_DIAG_SCAN_SPAN: usize = 0x40;
pub(crate) use er_title_flow::OWN_STEPPER_FALSE;
pub(crate) use er_title_flow::OWN_STEPPER_MENU_OPENED_NO;
/// Interval (frames) for logging the STAGE1d dialog state probe (FadeIn/Loop/TextFadeOut + latch).
pub(crate) const STAGE1D_RETRY_INTERVAL: u64 = 30;
/// Set by cap_sequence_iter_hook when the Sequence iterator first walks a MenuWindowJob child
/// (vt 2.7.2.0 0x142aae958): the main menu opened and its entries are registered (the title views
/// tick via a different pump). Stops the retry loop.
pub(crate) const MENU_ENTRIES_SEEN_NO: usize = false as usize;
pub(crate) const MENU_ENTRIES_SEEN_YES: usize = true as usize;
pub(crate) static MENU_ENTRIES_SEEN: AtomicUsize = AtomicUsize::new(MENU_ENTRIES_SEEN_NO);
pub(crate) use er_title_flow::OWN_STEPPER_MENU_OPENED;
/// Count of TitleTopDialog entry-vector dumps emitted (the Continue/Load-Game rows live there,
/// not in the FD4 tree).
pub(crate) static OWN_STEPPER_TITLETOP_DUMPS: AtomicUsize = AtomicUsize::new(MENU_TRACE_UNSEEN_SEQ);
/// Max TitleTopDialog entry dumps + the per-dump frame interval.
pub(crate) const OWN_STEPPER_TITLETOP_DUMP_CAP: usize = TraceSampleLimit::Value8 as usize;
/// Recon-only Load-Game fingerprint scan (`scan_dialog_for_loadgame`) counter + cap, run in the
/// post-open park, independent of the pre-open `OWN_STEPPER_TITLETOP_DUMPS`. The title rows are
/// TitleTopDialog registry entries, not FD4 jobs.
pub(crate) static OWN_STEPPER_LOADGAME_SCANS: AtomicUsize = AtomicUsize::new(MENU_TRACE_UNSEEN_SEQ);
pub(crate) const OWN_STEPPER_LOADGAME_SCAN_CAP: usize = TraceSampleLimit::Value12 as usize;
pub(crate) use er_title_flow::TITLE_STATE_OWNER_GONE;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const FORCE_PLAY_GAME_STATE_UNOBSERVED: i32 = -999;
/// One-shot "PlayGame requested" flag on the TitleStep owner. STEP_PlayGame only
/// runs its real load-trigger (`consume_owner300`, 1.16.2 0x140ca89e0, on owner+0x300,
/// gated at 1.16.2 0x140b0d70c) when this byte is nonzero, then clears it. The menu
/// "Continue" selection normally sets it; we set it so the forced PlayGame step
/// actually starts the load instead of resetting via GameStepWait.
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const TITLE_OWNER_PLAY_GAME_REQUEST_FLAG_OFFSET: usize =
    core::mem::offset_of!(TitleOwnerLayout, play_game_request_flag);
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const TITLE_OWNER_PLAY_GAME_REQUEST_FLAG_SET: u8 = true as u8;
/// The save slot STEP_PlayGame actually loads. Its handler (1.16.2 0x140b0d5b0) reads
/// `mov eax,[owner+0xbc]` and feeds it through submit -> validate -> pair, which
/// writes the value to GameMan+0x14 (the load value). The +0xac0 save slot only
/// feeds global+0x1200, not the load pair — so this is the field to select.
/// (`TITLE_OWNER_PLAY_GAME_SLOT_OFFSET` itself lives in er-title-flow, re-exported by the glob in
/// constants.rs.)
pub(crate) use er_title_flow::TITLE_STEP_GAME_STEP_WAIT;
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const TITLE_OWNER_JOB_PENDING_OFFSET: usize =
    core::mem::offset_of!(TitleOwnerLoadJobLayout, pending);
pub(crate) use er_title_flow::FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA;
/// Full sync slot deserialize 0x14067c590(ecx=slot) -- CSFeMan-less (verified): reads
/// the save, writes the real saved map to GameMan+0xc30, applies the character. The
/// cycle-breaker for slot loading (slot9-load-phase-machine-b80-csfeman-less-2026). 2.7.2.0 rva.
pub(crate) const DESERIALIZE_SLOT_RVA: usize = 0x67c590;
/// `GameMan::WriteSaveToSlot(slot, flushToDisk, blankSlot) -> char`. This writes a save; it does
/// not read one (er-save-suppress names it `SAVE_DISPATCH_CHAR_RVA`).
///
/// Decompile evidence at 1.16.2 0x14067b750 (2.7.2.0 0x14067ca50): early-bails on `CanShowSaveMenu()` and clears
/// `GameMan->saveRequested`; requires `GameMan->saveState == 0`; resolves `slot == -1` to
/// `GameMan->saveSlot`; allocates 0x280000 from the main heap; calls
/// `CS::ProfileSummary::MarkProfileIndexAsUsed(summary, slot)`; SERIALIZES game state into
/// that buffer via 0x14067ef00 (2.7.2.0; which builds a `DLMemoryOutputStream` and calls `Write` /
/// `Seek` / `GetGameDataVersion`); stamps `DLDateTime` into GameMan+0xb88; fetches the IO
/// device via [`IODEV_GETTER_RVA`] (2.7.2.0 0xe715c0) and writes the buffer out through (1.16.2) 0x140e6ec70;
/// then sets `saveState = 1` and clears `saveRequested`.
///
/// `blankSlot == 1` takes the `memset(buf, 0, 0x280000)` branch, i.e. it writes an erased
/// slot -- destructive. The 0x280000 buffer is the save write buffer.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SAVE_WRITE_TO_SLOT_RVA: usize = 0x67ca50;
#[cfg(feature = "quit-rows")]
pub(crate) use er_title_flow::GAME_MAN_RETURN_TITLE_JOB_PREDICATE_BC4_OFFSET;
#[cfg(feature = "quit-rows")]
pub(crate) use er_title_flow::GAME_MAN_RETURN_TITLE_JOB_PREDICATE_READY;
pub(crate) use er_title_flow::GAME_MAN_SAVED_MAP_C30_OFFSET;
/// submit_play_game 3-phase states: build CSFeMan -> deserialize slot -> re-submit
/// the real map. Driven one step per game-task tick.
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SUBMIT_PHASE_INIT: i32 = 0;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SUBMIT_PHASE_BUILT: i32 = 1;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SUBMIT_PHASE_DESER: i32 = 2;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const SUBMIT_PHASE_DONE: i32 = 3;
/// The world singletons are built by the MoveMapStep's own step machine (STEP_MsbLoad),
/// driven by per-frame update 0x140b01000(rcx=MoveMapStep, rdx=FD4TaskData) (2.7.2.0). The
/// MoveMapStep is held at InGameStep(owner+0x2e8)+0xe8. Pump it until child+0xd8 drains.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const MOVEMAPSTEP_UPDATE_RVA: usize = 0xb01000;
pub(crate) use er_title_flow::INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET;
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const INGAMESTEP_PENDING_D8_PENDING: i32 = 1;
/// play_game_submit-handoff discriminators on the InGameStep object: play_game_submit 0x140aed590
/// sets InGameStep+0xd8=1 (pending phase byte) and InGameStep+0x100=requested BlockId, so +0x100 ==
/// the saved BlockId (e.g. 0x1c000000) means the native request handoff ran; 0/unset means not.
pub(crate) const INGAMESTEP_PHASE_D8_OFFSET: usize = 0xd8;
pub(crate) const INGAMESTEP_REQ_BLOCKID_100_OFFSET: usize = 0x100;
/// 0x14067c7e0 (2.7.2.0) blanks the entire save container; it is not a load initiator. It stages
/// one memset-to-zero 0x280000 buffer into every container entry via (1.16.2) 0x140e6ec80 (callees
/// `memset` + `SLSaveContent` + `AllocateAligned`), submits on the write lane, and sets
/// `GameMan->saveState = 1`. It is not among the code xrefs of the read builder (1.16.2
/// 0x140e6eb80). Nothing here calls it; one trace hook observes it.
pub(crate) const BLANK_SAVE_CONTAINER_REQUEST_RVA: usize = 0x67c7e0;
/// Full-load (deserialize-arm) initiator 0x14067c4a0 (2.7.2.0): begins the slot read and
/// sets GameMan+0xb80=2 (the b80==2 deserialize arm), not b80=1 (the preview lane that
/// 0x14067c7e0 uses and that resets to 0 without deserializing). Runtime-proven the
/// preview lane never reaches b80==3; the b80=2 arm is the one the poll 0x14067a480
/// advances 2->3 (resident) so the full deserialize 0x14067c590 can run.
///
/// Its argument is not the slot. The game's only call site passes a hard zero (2.7.2.0):
///
/// ```text
/// 14082bbe0:  33 c9              xor  %ecx,%ecx
/// 14082bbe2:  e9 b9 08 e5 ff     jmp  0x14067c4a0
/// ```
///
/// On 1.16.2 `getXrefsTo` returned only that tail-call and one data reference. The initiator
/// forwards its argument as the third parameter of (1.16.2) `FUN_140e6eb80(io, 10, flag)`, whose
/// `if (flag == 0)` branch allocates and enqueues; non-zero enqueues nothing, returns 0, and `b80`
/// stays 0.
///
/// The slot is set beforehand by [`FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA`] (`0x14067bb10`) plus the
/// `GameMan+0xb78` selector write (bd `save-read-submit-67b1a0-arg-is-a-flag-not-a-slot-2026-08-26`).
pub(crate) const B80_FULL_LOAD_INITIATOR_RVA: usize = 0x67c4a0;
/// The only value the game ever passes to [`B80_FULL_LOAD_INITIATOR_RVA`] (a flag, not a slot).
pub(crate) const B80_FULL_LOAD_SUBMIT_FLAG: i32 = 0;
/// The menu's STEP_LoadSaveData initiator 0x14067c500(ecx=slot) (2.7.2.0): sets GameMan+0xb80=2
/// (the deserialize arm) the way the real Load-Game list does. Distinct from the
/// preview 0x67c7e0 (b80=1) and the 0x67c4a0 variant. Hooked for the b80-mount capture
/// to pin which initiator the real .co2 load fires and in what order.
pub(crate) const B80_LOAD_SAVE_DATA_INITIATOR_RVA: usize = 0x67c500;
/// GameMan save-load entry that reaches PlayerGameData::Deserialize -> CSGaitemImp::Deserialize.
/// Guarded during System quickload return-title transition so ProfileSelect OK cannot deserialize
/// into the live in-world player state before native title ownership is rebuilt.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SYSTEM_QUIT_GAMEMAN_LOAD_SAVE_RVA: u32 = 0x67d070;
/// CSGaitemImp::Deserialize leaf that crashes during in-world ProfileSelect OK handoff.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SYSTEM_QUIT_GAITEM_DESERIALIZE_RVA: u32 = 0x672430;
/// CSGaitemImp indexed-handle lookup used by ChrAsm::Deserialize after equipment stream reads.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SYSTEM_QUIT_GAITEM_LOOKUP_RVA: u32 = 0x672b10;
/// CSGaitemImp post-deserialize finalize/reindex path that panics while singleton state is reset.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const SYSTEM_QUIT_GAITEM_FINALIZE_RVA: u32 = 0x672970;
