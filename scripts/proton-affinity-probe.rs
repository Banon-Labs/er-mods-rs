// Proton CPU-affinity probe: what a Windows program sees of its CPUs and which single-CPU
// thread affinity masks Wine accepts. Elden Ring's Wwise thread creation fails, and the game
// asserts in MOSoundManager::Initialize, when SetThreadAffinityMask returns 0 (2.7.2.0
// 0x14228bcc3, 0x1422a55b2), so this shows which masks a launch from a given shell would refuse.
//
// Build (no cargo needed, xwin import libs):
//   rustc -O --target x86_64-pc-windows-msvc -C linker=lld-link \
//     -C link-arg=/LIBPATH:$HOME/.cache/cargo-xwin/xwin/sdk/lib/um/x86_64 \
//     -C link-arg=/LIBPATH:$HOME/.cache/cargo-xwin/xwin/sdk/lib/ucrt/x86_64 \
//     -C link-arg=/LIBPATH:$HOME/.cache/cargo-xwin/xwin/crt/lib/x86_64 \
//     -C target-feature=+crt-static scripts/proton-affinity-probe.rs -o <out>/proton-affinity-probe.exe
// Run it under the same Proton and prefix as the game, from the shell whose affinity is in question.
use std::ffi::c_void;

#[repr(C)]
struct SystemInfo {
    arch: u32,
    page: u32,
    min_addr: usize,
    max_addr: usize,
    active_mask: usize,
    nproc: u32,
    ptype: u32,
    gran: u32,
    level: u16,
    rev: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemInfo(si: *mut SystemInfo);
    fn GetCurrentProcess() -> *mut c_void;
    fn GetCurrentThread() -> *mut c_void;
    fn GetProcessAffinityMask(p: *mut c_void, pm: *mut usize, sm: *mut usize) -> i32;
    fn SetThreadAffinityMask(t: *mut c_void, m: usize) -> usize;
    fn GetLastError() -> u32;
    fn GetActiveProcessorCount(group: u16) -> u32;
}

fn main() {
    unsafe {
        let mut si: SystemInfo = std::mem::zeroed();
        GetSystemInfo(&mut si);
        let (mut pm, mut sm) = (0usize, 0usize);
        GetProcessAffinityMask(GetCurrentProcess(), &mut pm, &mut sm);
        println!(
            "nproc={} active={} sysinfo_mask={:#x} process_mask={:#x} system_mask={:#x}",
            si.nproc,
            GetActiveProcessorCount(0xffff),
            si.active_mask,
            pm,
            sm
        );
        let t = GetCurrentThread();
        // Masks to try: hex arguments if given, else every single-CPU mask 1<<0 .. 1<<15.
        let args: Vec<usize> = std::env::args()
            .skip(1)
            .filter_map(|a| usize::from_str_radix(a.trim_start_matches("0x"), 16).ok())
            .collect();
        let masks: Vec<usize> = if args.is_empty() { (0..16).map(|i| 1usize << i).collect() } else { args };
        for m in masks {
            let r = SetThreadAffinityMask(t, m);
            let err = if r == 0 { GetLastError() } else { 0 };
            println!("SetThreadAffinityMask({m:#x}) -> {r:#x} err={err}");
        }
    }
}
