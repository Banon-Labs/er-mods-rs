// er-title-flow: title/autoload/switch orchestration for the host DLL. The windows-only modules
// are a flat include! layout; `compat` maps their glob imports onto this crate's constants, the
// shared crates, and the `host` function-pointer boundary. title_load_step_hooks.rs and
// title_tick_cover.rs are one module split at a function boundary for the file-size gate.
// PARITY: Debt -- see constants_moved.rs; the split files kept their import blocks whole.
//
// Every game address this crate declares is a native ELDEN RING 2.7.2.0 rva, refused by the
// er-game-base resolvers on any other build. Addresses quoted in prose across these files are
// 2.7.2.0 too unless labelled with another build: 1.16.2 for the deobf image and the named Ghidra
// dump (`FUN_<1.16.2 VA>`), 1.16.1 for the older dump the early RE used, 1.17 for the 1.17.x
// images. A label may cover a whole sentence or paragraph ("the addresses below are 1.16.2's").
#![allow(unused_imports)]
// PARITY: Debt -- this suppresses clippy::missing_safety_doc (a clippy::all lint) for the
// whole crate, so this crate's reported zero rests on it rather than on written contracts.
// The unsafe fns here read live game memory and each needs a real `# Safety` section.
#![allow(clippy::missing_safety_doc)]
// The game bindings are `[target.'cfg(windows)'.dependencies]`, so everything that uses them is
// `#[cfg(windows)]`. `boot_hold`, `autoload_route` and the constant table stay host-visible: they
// are pure predicates/data and carry the host-runnable tests. The host build is warning-clean
// without the sibling shells' `#![cfg_attr(not(windows), allow(dead_code, unused_imports))]`, so
// that allow is deliberately absent.

pub mod autoload_route;
pub mod boot_hold;
#[cfg(windows)]
pub mod compat;
pub mod constants_moved;
#[cfg(windows)]
pub mod host;

pub use constants_moved::*;
#[cfg(windows)]
pub use host::{TitleFlowHost, install_host};

// Autoload/own-load/own-stepper cluster, re-exported to er-quickload through its
// `experiments::title` glob shim. The three `constants_*` tables are separate files because
// folding them into `constants_moved.rs` would pass the 3,200-line file-size gate.
#[cfg(windows)]
include!("constants_own_load_pump.rs");
#[cfg(windows)]
include!("constants_autoload_state.rs");
#[cfg(windows)]
include!("constants_return_title.rs");
#[cfg(windows)]
include!("own_stepper_idx6_memory.rs");

// Every include! below reads or patches live game memory through the windows-only bindings above.
#[cfg(windows)]
include!("product_autoload_gates.rs");
#[cfg(windows)]
include!("title_load_step_hooks.rs");
#[cfg(windows)]
include!("title_tick_cover.rs");
// The read-only ending-request (`cVar10`) entry probe: it hooks `MOVEMAP_ADVANCER_RVA` and reads
// the same GameMan/menuData fields the cover logic does.
#[cfg(windows)]
include!("movemap_advancer_probe.rs");
#[cfg(windows)]
include!("profile_select_flow.rs");
#[cfg(windows)]
include!("native_title_job.rs");
#[cfg(windows)]
include!("dlc_roots_self_heal.rs");
