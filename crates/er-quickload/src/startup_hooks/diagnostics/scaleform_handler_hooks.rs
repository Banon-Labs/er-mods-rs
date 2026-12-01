//! Scaleform handler construction and destruction, recorded so a use-after-free can be named.
//!
//! The ctor hook adds the object to a live set and forwards; the dtor hook skips a destructor for an
//! object not in the set. Installed by `system_quit_ownership_repro.rs`.

use super::*;

/// Scaleform handler constructor hook (2.7.2.0 0x1411abdd0). rcx = the object being constructed
/// (the 0x58 handler embedded at container+0x40), rdx = parent. Records the object in
/// SCALEFORM_HANDLER_LIVE, then forwards to the original ctor (which returns the object pointer).
pub(crate) unsafe extern "system" fn scaleform_handler_ctor_hook(
    obj: usize,
    parent: usize,
) -> usize {
    let orig = SCALEFORM_HANDLER_CTOR_ORIG.load(Ordering::SeqCst);
    SCALEFORM_HANDLER_CTORS.fetch_add(1, Ordering::SeqCst);
    if obj != 0
        && let Ok(mut live) = SCALEFORM_HANDLER_LIVE.lock()
    {
        // Bounded: a real leak drops the oldest entries; recent objects are still tracked.
        if live.len() >= SCALEFORM_HANDLER_LIVE_CAP {
            live.remove(0);
        }
        live.push(obj);
    }
    let _ = parent;
    if orig == HOOK_ORIGINAL_UNSET || orig == 0 {
        return obj;
    }
    let f: unsafe extern "system" fn(usize, usize) -> usize = unsafe { std::mem::transmute(orig) };
    unsafe { f(obj, parent) }
}

/// Scaleform handler inner destructor hook (2.7.2.0 0x1411abe60). rcx = the object. A live object
/// is removed from the set and forwarded. One not in the set is a double-free (the repeated-switch
/// ProfileSelect UAF), where the original would walk its garbage intrusive list: it is logged and
/// counted, and the original is skipped.
pub(crate) unsafe extern "system" fn scaleform_handler_dtor_hook(obj: usize) {
    let orig = SCALEFORM_HANDLER_DTOR_ORIG.load(Ordering::SeqCst);
    SCALEFORM_HANDLER_DTORS.fetch_add(1, Ordering::SeqCst);
    let live = if obj == 0 {
        false
    } else if let Ok(mut set) = SCALEFORM_HANDLER_LIVE.lock() {
        if let Some(pos) = set.iter().rposition(|&a| a == obj) {
            set.swap_remove(pos);
            true
        } else {
            false
        }
    } else {
        // Lock unavailable: forward rather than skip a legitimate destructor.
        true
    };
    if !live {
        let n = SCALEFORM_HANDLER_DOUBLE_FREES.fetch_add(1, Ordering::SeqCst) + 1;
        SCALEFORM_HANDLER_LAST_DOUBLE_FREE_OBJ.store(obj, Ordering::SeqCst);
        if n <= 32 {
            let parent = unsafe { safe_read_usize(obj + 0x18) }.unwrap_or(0);
            let list_head = unsafe { safe_read_usize(obj + 0x28) }.unwrap_or(0);
            let phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
            append_crash_log(format_args!(
                "scaleform-handler-guard: DOUBLE-FREE #{n} of handler obj=0x{obj:x} container=0x{:x} parent(+0x18)=0x{parent:x} list_head(+0x28)=0x{list_head:x} quickload_phase={phase} -- SKIPPED inner dtor (would have walked freed list) to prevent the ProfileSelect UAF crash",
                obj.wrapping_sub(0x40)
            ));
        }
        return;
    }
    if orig == HOOK_ORIGINAL_UNSET || orig == 0 {
        return;
    }
    let f: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(orig) };
    unsafe { f(obj) };
}
