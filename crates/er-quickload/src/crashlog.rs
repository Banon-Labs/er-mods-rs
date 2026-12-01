//! Crash and exit logging: the vectored handler, exit-path hooks, unhandled-exception filter,
//! debug watchpoints and software breakpoints.

include!("crashlog/veh_exit_hooks.rs");
include!("crashlog/module_resolution.rs");
