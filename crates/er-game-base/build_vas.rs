// Image VAs that more than one crate's `build.rs` reads the 2.7.2.0 image at, declared once.
//
// A build script is compiled before and apart from its crate, so it cannot import
// `er_game_base::rva`; each VA here is the build-time half of the `*_RVA` of the same name in
// `src/rva.rs` (`scripts/rva-alias-allowlist.txt` files the pair as a role alias). This file is
// not compiled into er-game-base. Each build script that needs it `include!`s it inside an
// `#[allow(dead_code)]` module, so a script that reads one VA does not warn about the other.

/// `GLOBAL_GameMan` (`er_game_base::rva::GAME_MAN_SINGLETON_RVA`). Read by the build scripts of
/// er-quit-menu-core and er-save-suppress, which assemble `mov rax,[rip+GameMan]` into their pins.
pub const GAME_MAN_SINGLETON_VA: u64 = 0x143d709a8;

/// "A menu has the mouse" (`er_game_base::rva::MENU_HAS_MOUSE_RVA`). The build scripts of
/// er-npc-summons and er-overlay-input assemble `MENU_HAS_MOUSE_PROLOGUE` from the image here.
pub const MENU_HAS_MOUSE_VA: u64 = 0x140766b00;
