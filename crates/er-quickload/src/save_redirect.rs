//! Save-source override: Win32/ntdll file-API detours that redirect save IO to a staged tree.

use super::*;

mod path_hooks;
pub(crate) use path_hooks::*;

mod file_ops;
pub(crate) use file_ops::*;
