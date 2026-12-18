#[allow(unused_imports)]
use super::*;

// Portrait same-identity bridge hold oracles: what the make-before-break bridge kept across a
// character switch, and whether anything ever confirmed or refuted it.
//
// When the incoming character's ProfileSummary name hash matches the published head's at the switch
// rearm, the previous head keeps displaying until the new one is ready. On a same-slot repeat load
// both hashes come from the same record, so that comparison alone can never fail.
//
// Read the three together:
//   holds > 0, revocations == 0, unproven == 0
//       the healthy shape. Every hold was superseded by that window publishing its own head.
//   revocations > 0
//       a held head was dropped because the record it was about to be rebuilt from disagreed with
//       the fingerprint taken from the picked save's own bytes: a defect in the record (an intact
//       record cannot produce one). Gate on `unproven`, not on this.
//   unproven > 0
//       a hold rode an entire loading window without publishing or being refuted, so the head shown
//       cannot be attributed to the character that loaded (log: `portrait-LOADWIN verdict ...
//       cause=displayed-stale`). The one worth failing a run on.
//   holds == 0 everywhere
//       either no character switch happened, or every switch legitimately cleared. Check
//       `oracle_portrait_loadwin_total` before reading a zero here as a pass.

pub(super) fn write_portrait_bridge_hold_oracles(body: &mut String) {
    push_json_usize(
        body,
        "oracle_portrait_bridge_same_identity_holds",
        er_telemetry_core::counters::PORTRAIT_BRIDGE_SAME_IDENTITY_HOLDS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_bridge_hold_revocations",
        er_telemetry_core::counters::PORTRAIT_BRIDGE_HOLD_REVOCATIONS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_bridge_hold_unproven",
        er_telemetry_core::counters::PORTRAIT_BRIDGE_HOLD_UNPROVEN.load(Ordering::SeqCst),
    );
    // The live latch, as slot+1 (0 = no hold outstanding); set after the window closed means the
    // hold never resolved.
    push_json_usize(
        body,
        "oracle_portrait_bridge_hold_provisional_slot",
        er_telemetry_core::counters::PORTRAIT_BRIDGE_HOLD_PROVISIONAL.load(Ordering::SeqCst),
    );
}
