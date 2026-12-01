//! Resolving the game functions this crate calls, for the build that is actually running.
//!
//! Every address in this crate is a compile-time 2.7.2.0 RVA. A call through one on another build
//! lands in whatever now occupies those bytes, usually mid-function, with no unwind information.
//! [`er_game_base::game_build::resolve_game_address`] passes an address through on 2.7.2.0 and
//! refuses it elsewhere; a refusal means the caller skips the call and says so.
//!
//! `resolve_game_address` logs each refusal, and this crate adds one line naming the inert feature,
//! once per name for the process: an unbounded refusal in a recurring task once logged 339,764
//! lines.
//!
//! Addresses the process discovers itself (AOB hits, vtable reads, trampolines) are already on the
//! running build and must not go through here.

use std::sync::Mutex;

/// Names already reported inert, so the log line below is emitted once per name.
///
/// A `Vec`: at most ~40 names, linearly scanned.
static REPORTED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// `module_base + rva` on 2.7.2.0, or `None` on any other build.
///
///
/// `what` should be the engine's own name for the function: it is what the log reader has to go on.
pub fn resolve(module_base: usize, rva: usize, what: &'static str) -> Option<usize> {
    match er_game_base::game_build::resolve_game_address(module_base + rva, what) {
        Some(address) => Some(address),
        None => {
            report_once(what);
            None
        }
    }
}

/// Log that `what` is refused on this build -- the first time, and only the first time.
///
///
/// A poisoned lock counts as "already reported": better a lost log line than a panic in a
/// game-loaded DLL.
fn report_once(what: &'static str) {
    let Ok(mut reported) = REPORTED.lock() else {
        return;
    };
    if reported.contains(&what) {
        return;
    }
    reported.push(what);
    crate::log_line(&format!(
        "[build-import] NATIVE UNAVAILABLE: `{what}` was measured on 2.7.2.0 and the running \
         build is another, so every call to it is refused. Whatever depends on it is inert for \
         this session; see the UNSUPPORTED GAME BUILD line in the address log."
    ));
}

/// Resolve a whole group of natives, reporting every name that is refused rather than the
/// first.
///
///
/// So a reader fixes every missing address in one rebuild.
pub fn resolve_all<const N: usize>(
    module_base: usize,
    wanted: [(usize, &'static str); N],
) -> Result<[usize; N], Vec<&'static str>> {
    let mut out = [0usize; N];
    let mut missing = Vec::new();
    for (index, (rva, what)) in wanted.into_iter().enumerate() {
        match resolve(module_base, rva, what) {
            Some(address) => out[index] = address,
            None => missing.push(what),
        }
    }
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(missing)
    }
}

/// The natives already reported inert on this build, in the order they were first refused.
///
/// So a run that applied nothing names what was missing instead of printing zeroes. A poisoned lock
/// yields an empty list, still a failure report.
pub fn inert() -> Vec<&'static str> {
    REPORTED
        .lock()
        .map(|names| names.clone())
        .unwrap_or_default()
}
