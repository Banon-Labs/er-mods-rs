//! Tier A: is this process running under Wine/Proton?
//!
//! Wine's `ntdll.dll` exports `wine_get_version`; native Windows' does not. That one export probe
//! was copied four times -- twice in `er-quickload` under the same name, once inverted there as
//! `is_native_windows`, and once in `er-loading-portrait` -- and every copy asked the same
//! question and got the same answer. It lives here once.
//!
//! The answer is cached for the life of the image. ntdll's export table does not change after
//! load, so a later probe cannot answer differently. Every cdylib links its own copy of this crate,
//! so each DLL keeps its own cache, exactly as each copy did before.

use core::sync::atomic::{AtomicU8, Ordering};

const UNKNOWN: u8 = 0;
const NATIVE: u8 = 1;
const WINE: u8 = 2;

static CACHED: AtomicU8 = AtomicU8::new(UNKNOWN);

/// True under Wine/Proton, detected by Wine's `ntdll!wine_get_version` export. Cached.
pub fn running_under_wine() -> bool {
    cached(&CACHED, probe)
}

/// Return the cached answer, or run `probe` once and cache what it says.
fn cached(cache: &AtomicU8, probe: impl FnOnce() -> bool) -> bool {
    match cache.load(Ordering::SeqCst) {
        NATIVE => return false,
        WINE => return true,
        _ => {}
    }
    let wine = probe();
    cache.store(if wine { WINE } else { NATIVE }, Ordering::SeqCst);
    wine
}

// Signatures match the other declarations in this crate (`game_build.rs`, `build_id.rs`):
// `clashing_extern_declarations` refuses a second spelling of the same import.
#[cfg(windows)]
unsafe extern "system" {
    fn GetModuleHandleA(module_name: *const u8) -> isize;
    fn GetProcAddress(module: usize, name: *const u8) -> usize;
}

/// The uncached probe: does the loaded `ntdll.dll` export `wine_get_version`?
#[cfg(windows)]
fn probe() -> bool {
    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    ntdll != 0
        && unsafe { GetProcAddress(ntdll as usize, c"wine_get_version".as_ptr().cast()) } != 0
}

/// Host builds are not Wine.
#[cfg(not(windows))]
fn probe() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    #[test]
    fn unknown_runs_the_probe_once_and_caches_its_answer() {
        for answer in [false, true] {
            let cache = AtomicU8::new(UNKNOWN);
            let calls = Cell::new(0);
            let probe = || {
                calls.set(calls.get() + 1);
                answer
            };
            assert_eq!(cached(&cache, probe), answer);
            assert_eq!(
                cache.load(Ordering::SeqCst),
                if answer { WINE } else { NATIVE }
            );
            assert_eq!(cached(&cache, probe), answer);
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn a_cached_answer_never_runs_the_probe() {
        for (state, answer) in [(NATIVE, false), (WINE, true)] {
            let cache = AtomicU8::new(state);
            assert_eq!(
                cached(&cache, || panic!("probe ran with a cached answer")),
                answer
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn a_host_build_is_not_wine() {
        assert!(!running_under_wine());
    }
}
