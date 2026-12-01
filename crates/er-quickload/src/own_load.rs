//! Own-load: feeds a save slot to the native parser and drives the load without the title menu.

use super::*;

mod drive;
pub(crate) use drive::*;

mod loaders;
pub(crate) use loaders::*;

mod request_wait_guard;
pub(crate) use request_wait_guard::*;
