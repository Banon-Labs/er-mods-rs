#[allow(unused_imports)]
use super::*;

// === Stats-panel per-slot neutral-background textures ===========================================
// The stats-panel mode blanks the character render (`stats_panel_enabled`) and gives each
// ProfileSelect face box a neutral background: one in-memory TPF per slot registered via
// CS::CreateTpfResCap under a unique key, then that slot's native
// `menu_dummyprofileface_NN -> systex_menu_profileMM` Scaleform bind target redirected to the key
// (a Scaleform-repo miss bridges to GLOBAL_TexRepository by name). The dummy-face shapes are the
// visible per-row boxes (05_010 RE). A texture upload has no per-frame render cost.
/// Last-error codes for `STATS_PANEL_LAST_ERROR` (a memory-read oracle).
pub(crate) const STATS_PANEL_ERR_NONE: usize = 0;
pub(crate) const STATS_PANEL_ERR_TPF_REPO_NULL: usize = 1;
pub(crate) const STATS_PANEL_ERR_TEX_REPO_NULL: usize = 2;
pub(crate) const STATS_PANEL_ERR_BLOB_EMPTY: usize = 3;
pub(crate) const STATS_PANEL_ERR_PANIC: usize = 4;
pub(crate) const STATS_PANEL_ERR_RESCAP_NULL: usize = 5;
pub(crate) const STATS_PANEL_ERR_BASE_UNRESOLVED: usize = 6;
/// Bitmask (bit N = slot N) of slots whose native bind target we have redirected at least once.
pub(crate) use er_telemetry_core::counters::STATS_PANEL_BIND_REDIRECT_MASK;
/// Count of bind-observer target rewrites that pointed a dummy-face bind at our key.
pub(crate) use er_telemetry_core::counters::STATS_PANEL_BIND_REDIRECTS;
/// Count of native `CreateTpfResCap` register attempts across all slots.
pub(crate) use er_telemetry_core::counters::STATS_PANEL_TEX_REGISTER_ATTEMPTS;
/// Count of failed/abandoned register attempts (precondition miss or caught panic).
pub(crate) use er_telemetry_core::counters::STATS_PANEL_TEX_REGISTER_FAILURES;
/// Bitmask (bit N = slot N) of slots whose neutral-bg texture is registered in the repos.
pub(crate) use er_telemetry_core::counters::STATS_PANEL_TEX_REGISTERED_MASK;
/// Last error code (see `STATS_PANEL_ERR_*`).
pub(crate) static STATS_PANEL_LAST_ERROR: AtomicUsize = AtomicUsize::new(STATS_PANEL_ERR_NONE);

pub(crate) use er_title_flow::TitleStepState;
/// Human name for a TitleStep committed/requested state value (out-of-range -> "?").
pub(crate) fn title_step_state_name(v: i32) -> &'static str {
    match v {
        0 => "Min",
        2 => "BeginLogo",
        3 => "BeginTitle",
        4 => "BeginNewGame",
        5 => "PlayGame",
        6 => "GameStepWait",
        7 => "EndFlow",
        8 => "EndFlowWait",
        10 => "MenuJobWait",
        11 => "Finish",
        _ => "?",
    }
}
pub(crate) use er_title_flow::TITLE_STEP_END_FLOW;
pub(crate) use er_title_flow::TITLE_STEP_END_FLOW_WAIT;

pub(crate) const TITLE_STEP_BEGIN_TITLE: i32 = TitleStepState::BeginTitle as i32;
/// STEP_BeginLogo (idx2, 2.7.2.0 handler 0x140b0de70): the native press-any-button advance target.
/// The parked press-any-button screen is the first state 10; the engine's own press handler
/// (1.16.2 0x140b0b6b0) issues SetState(owner, 2), then the native pump advances 2->3->10, building
/// the full main menu (Continue / Load-Game item d180 / New Game / ...); SetState(3)=BeginTitle
/// alone builds only the BackScreen (c000). STEP_BeginLogo hard-asserts the session singleton
/// 0x14458ff38 (2.7.2.0) at entry, so SetState(2) only when that is non-null.
pub(crate) const TITLE_STEP_BEGIN_LOGO: i32 = TitleStepState::BeginLogo as i32;
/// Cleared value (0) for the BeginLogo list-build gate [owner+0xb8].
pub(crate) const TITLE_OWNER_BEGINLOGO_GATE_CLEAR: u32 = false as u32;
pub(crate) use er_title_flow::TITLE_OWNER_MENU_HOLDER_E0_OFFSET;
pub(crate) use er_title_flow::TITLE_OWNER_MENU_LIST_130_OFFSET;

pub(crate) use er_title_flow::TITLE_TOP_DIALOG_OPEN_MENU_RVA;
pub(crate) use er_title_flow::TITLE_TOP_DIALOG_VTABLE_RVA;
/// CS::MenuWindow vtable 0x142a98bd0 (.?AVMenuWindow@CS@@) (2.7.2.0 RVA). The live MenuWindow* the live
/// Load-Game dialog factory needs as its rdx call-frame arg. Located by the active-screen scan.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const MENU_WINDOW_VTABLE_RVA: usize = 0x2a98bd0;
/// CS::MenuWindowProxy vtable 0x142a99488 (2.7.2.0 RVA). The proxy variant of MenuWindow that the
/// active-screen array may hold instead of the concrete MenuWindow; either is a valid factory rdx.
#[allow(dead_code)] // Retained RE address: decoded from the game binary, no live caller today.
pub(crate) const MENU_WINDOW_PROXY_VTABLE_RVA: usize = 0x2a99488;

/// Runtime-measured: the 10 slots of the active-screen array (2.7.2.0 0x143d74960) each hold a
/// menu model renderer (vtable 2.7.2.0 0x142b852c8 CSMenuProfModelRend / 1.16.2 0x142b7f310
/// CSMenuAsmModelRend), not screen/group controllers. TitleTopDialog is at owner+0xe0 (gated on
/// TITLE_TOP_DIALOG_VTABLE_RVA); the live MenuWindow* is read by `locate_live_loadgame_node` from
/// the SceneProxy back-ref at proxy+0x20.
///
/// Field-scan stride: one qword pointer per step (also the SceneProxy diagnostic scan stride).
#[allow(dead_code)] // Retained RE constant: no live reader today, kept with the table it was decoded into.
pub(crate) const FIELD_SCAN_STRIDE: usize = 8;

pub(crate) use er_title_flow::DIALOG_SCENE_PROXY_CAPTURE_A38_OFFSET;
pub(crate) use er_title_flow::LIVE_DIALOG_FACTORY_RVA;
/// SceneProxy MenuWindow back-ref: the live MenuWindow* sits at proxy+0x20 (1.16.2 ctor 0x14074a735).
#[allow(dead_code)] // Retained RE offset: decoded struct layout, no live reader today.
pub(crate) const SCENE_PROXY_MENU_WINDOW_20_OFFSET: usize = 0x20;
pub(crate) use er_title_flow::SCENE_OBJ_PROXY_CONTEXT_20_OFFSET;
pub(crate) use er_title_flow::TITLE_PRESS_START_SET_VISIBLE_RVA;
/// Lower-level GFx visibility setter (2.7.2.0 `0x140d87970`). It has one
/// code caller, the SceneObjProxy wrapper above. The hook only forces false for the latched
/// PressStart CSScaleformValue pointer, not globally.
pub(crate) const TITLE_GFX_VALUE_SET_VISIBLE_RVA: usize = 0xd87970;
pub(crate) static TITLE_GFX_VALUE_SET_VISIBLE_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::TITLE_GFX_VALUE_SET_VISIBLE_INSTALLED;
pub(crate) use er_telemetry_core::counters::TITLE_GFX_VISIBLE_TITLE_FADEIN_SEEN;
pub(crate) use er_title_flow::TITLE_PRESS_START_GFX_VALUE;
/// Small fixed set of title text CSScaleformValue pointers that must remain hidden while the
/// branch-owned `05_001_Title_Logo` replacement surface is visible. One slot was insufficient:
/// ProgressInfo/Install_ProgressInfo/CopyrightText can overwrite the original PressStart value.
pub(crate) static TITLE_TEXT_GFX_VALUES: [AtomicUsize; 8] = [
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS),
];
pub(crate) use er_telemetry_core::counters::TITLE_PRESS_START_GFX_FORCE_FALSE_CALLS;
pub(crate) use er_telemetry_core::counters::TITLE_TEXT_GFX_VALUE_COUNT;
pub(crate) static TITLE_PRESS_START_GFX_FORCE_FALSE_LAST_VALUE: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub(crate) static TITLE_PRESS_START_GFX_FORCE_FALSE_LAST_REQUESTED: AtomicUsize =
    AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
#[cfg(feature = "quit-rows")]
/// Named child SceneObjProxy binder (2.7.2.0 `0x14074b5f0`). TitleTopDialog ctor calls it with
/// r8="PressStart" and output `dialog+0xb78`. Called from this side, never hooked: it is variadic,
/// so no fixed-arity detour is argument-transparent on it.
pub(crate) const TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA: usize =
    er_game_base::rva::TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA;
/// The hook site that replaced it: the fixed-arity constructor the binder calls once the name is
/// formatted. Same binds, same post-bind state, no varargs across the detour.
pub(crate) const SCENE_OBJ_PROXY_CTOR_NAME_BIND_RVA: usize =
    er_game_base::rva::SCENE_OBJ_PROXY_CTOR_NAME_BIND_RVA;
pub(crate) use er_game_base::rva::{
    SCENE_OBJ_NAME_INDIRECT_38_OFFSET, SCENE_OBJ_NAME_INDIRECT_TEXT_10_OFFSET,
};
pub(crate) static TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_ORIG: AtomicUsize =
    AtomicUsize::new(HOOK_ORIGINAL_UNSET);
/// The hook is live. Set only after `MH_ApplyQueued` succeeds, so the oracle that reports it stays
/// honest about a failed install; use [`TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_CLAIMED`] to decide
/// whether to attempt one.
pub(crate) static TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_INSTALLED: AtomicUsize =
    AtomicUsize::new(0);
/// Someone has already attempted the install -- claimed with a `swap`, before any work.
///
/// The install has two owners (the `START_PROFILE_STATS_TEXT` and
/// `START_TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND` threads; two `Once` gates cannot dedupe each
/// other), and `_INSTALLED` is set only on success, so without the claim the second thread logs a
/// false `HOOK REGISTRY COLLISION` (`MH_ERROR_ALREADY_CREATED`). A claim, not a retry latch: both
/// reachable failures (`MH_ERROR_ALREADY_CREATED`, a refused/unmapped address) are permanent.
pub(crate) static TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_CLAIMED: AtomicUsize = AtomicUsize::new(0);
pub(crate) use er_telemetry_core::counters::TITLE_PROFILE_FACE_BIND_HITS;
pub(crate) use er_telemetry_core::counters::TITLE_PROFILE_FACE_LAST_PROXY;
pub(crate) use er_telemetry_core::counters::TITLE_PROFILE_FACE_LAST_VALUE;
