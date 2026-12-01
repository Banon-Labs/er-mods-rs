use super::*;

/// Arm the readiness-gated press-any-button advance.
pub(crate) fn pab_advance_enabled() -> bool {
    if autoload_disabled() {
        return false;
    }
    !save_override_telemetry_only()
}
/// Title-animation speedup factor for the pab_dismiss -> menu_open transition:
/// `TITLE_ANIM_SPEEDUP_DEFAULT` on real autoload runs, `TITLE_ANIM_SPEEDUP_MIN` (no scaling) when
/// autoload is off or the run is telemetry-only.
pub(crate) fn title_anim_speedup_factor() -> f32 {
    if autoload_disabled() || save_override_telemetry_only() {
        TITLE_ANIM_SPEEDUP_MIN
    } else {
        TITLE_ANIM_SPEEDUP_DEFAULT
    }
}

/// True when the title-anim speedup lever is armed (factor > 1.0).
pub(crate) fn title_anim_speedup_enabled() -> bool {
    title_anim_speedup_factor() > TITLE_ANIM_SPEEDUP_MIN
}

/// Title cover: suppress only the native `05_000_Title` MenuWindowJob visual wrapper while the
/// autoload runs (`05_001_Title_Logo` is the replacement surface, not suppressed).
pub(crate) fn title_native_menu_visual_suppression_enabled() -> bool {
    // Not gated on `loading-cover`: the boot autoload's handoff runs through this surface (without
    // it, runs 2026-09-13 10:33-10:39 sat at the title with `c30=0xa010000 level=9 player=false`).
    if autoload_disabled() {
        return false;
    }
    !save_override_telemetry_only()
}

pub(crate) fn splash_skip_enabled() -> bool {
    crate::autoload_cover_gates::splash_skip_required(
        product_autoload_enabled(),
        own_load_enabled(),
    )
}
/// Force offline boot; see `autoload_cover_gates::online_disable_required`.
pub(crate) fn online_disable_enabled() -> bool {
    crate::autoload_cover_gates::online_disable_required(
        product_autoload_enabled(),
        own_stepper_enabled(),
    )
}
