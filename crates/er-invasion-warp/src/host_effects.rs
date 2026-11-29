//! Which of Seamless's own game rules this host has turned on, for publishing onto its lobby.
//!
//! `lobby_publish` tells an invader where a host is; this tells them whether the world is open to
//! invaders and whether the host used the Dried Fingers, Seamless's own "Attracts more invaders"
//! item (`MODGOODSNAME_DRIEDFINGERITEM`; not a game good, and a live host who used it carried no
//! `SpEffectParam` 28 and no `iconId` 20200).
//!
//! Every rule Seamless toggles lives in one bitfield, the qword at `session+0x00`. Its three
//! rulebook rows are byte-identical actions differing only in mask and message id, read out of
//! `vendor-archive/seamless/ersc-2.0.1.dll`:
//!
//! ```text
//! ersc+0x25a8c:  xor rcx,0x10000   ; OPTIONSELECT_TOGGLEPVP,           message 0x6fff43e1
//! ersc+0x25c0c:  xor rcx,0x20000   ; OPTIONSELECT_TOGGLEPVPTEAMS,      message 0x6fff43e2
//! ersc+0x25d8c:  xor rcx,0x40000   ; OPTIONSELECT_TOGGLEFRIENDLYFIRE,  message 0x6fff43e3
//! ```
//!
//! Those are the only `xor r64, <single bit>` sites in the module, and the row table at
//! `ersc+0x2a1e0` jumps into the Themida-protected `ERSC` section, so the rest came from the live
//! qword. Two runs, identical but for one setting:
//!
//! ```text
//! ersc_settings.ini allow_invaders = 1   (br-20260915-183757-9c51)
//!   0x0 -> 0x11        session live (0x1 and 0x10 together)
//!   0x11 -> 0x100011   changed 0x100000
//!   0x100011 -> 0x100111   changed 0x100
//!
//! ersc_settings.ini allow_invaders = 0   (br-20260915-184252-7424)
//!   0x0 -> 0x11        session live
//!   0x11 <-> 0x19      0x8 flapping, and nothing else ever sets
//! ```
//!
//! So [`ALLOW_INVADERS`] is `0x100000`. No bit is the Dried Fingers (`0x100000` was set before any
//! use, `0x80000` was clear on a host using it; `0x100` is unexplained); the log diffs the whole
//! qword whenever it moves.

/// What joins two rule names in the published value (the key is documented comma-separated).
pub const RULE_NAME_SEPARATOR: &str = ",";

/// `ersc_settings.ini` `allow_invaders`, measured by differential (see the module docs); read from
/// the settings file when the session is built.
pub const ALLOW_INVADERS: u64 = 0x10_0000;

/// The rules published to invaders: wire name and bit. Names, not masks, since the lobby outlives
/// a Seamless build. The rulebook toggles in [`MEASURED`] are not published; the Dried Fingers is
/// published beside these from a latch ([`DRIED_FINGERS_NAME`]).
pub const TABLE: &[(&str, u64)] = &[("allow_invaders", ALLOW_INVADERS)];

/// What the Dried Fingers rule is called on the wire. Latched, because no readable bit holds it.
/// Run `br-20260915-202555-3500`, session from Seamless's own `show`, baseline re-taken once
/// settled; a confirmed use changed:
///
/// | scope | changed |
/// |---|---|
/// | `ersc.dll` `.data`, 32,924 bytes | nothing |
/// | every writable page of `ersc.dll`, 11.5 MB | nothing |
/// | the session object's first 4 KB | nothing |
///
/// Control: an ordinary item on the same session moves exactly two session fields.
///
/// The latch is keyed to the advertisement lobby: the item cannot be activated twice in one hosted
/// session, and a new session declares a new lobby. Not the session address, which Seamless reuses
/// across a rehost (run `br-20260915-210236-4479`, used once, rehosted):
///
/// ```text
/// er_invasion_warp_effects = allow_invaders,dried_fingers on lobby 0x1860000265cce34
/// er_invasion_warp_effects = allow_invaders,dried_fingers on lobby 0x186000026634b46
/// host-rules: session 0x469ac930      <- the only address in the whole run
/// ```
///
pub const DRIED_FINGERS_NAME: &str = "dried_fingers";

/// `EquipParamGoods` row `0x7fde6c`, Seamless's own injected Dried Fingers.
///
/// Confirmed two ways: statically, `ersc+0x4640b` writes this id beside the only reference to
/// `MODGOODSNAME_DRIEDFINGERITEM`; live, `ChrIns+0x164` read `0x407fde6c` after a use and
/// `0x407fde64` before one.
const DRIED_FINGERS_ROW: u32 = 0x7f_de6c;

/// `CS::ChrIns::confirmedUsedGoods` -- the id of the goods the player actually confirmed using.
///
/// Read out of `CS::ChrIns::GetToUseItemId`. An `ItemId`: category in the top nibble, row in the
/// low 28 bits (`0x407fde64` is goods row `0x7fde64`).
const CHR_INS_CONFIRMED_USED_GOODS: usize = 0x164;

/// The goods category in the top nibble of an `ItemId`.
const ITEM_CATEGORY_GOODS: u32 = 0x4000_0000;

/// The mask that separates the category from the row.
const ITEM_CATEGORY_MASK: u32 = 0xf000_0000;

/// The rules this module can name, for the log: each from its own toggle action, so toggling pvp
/// in game must flip `0x10000` and nothing else, or the read is of the wrong object.
const MEASURED: &[(&str, u64)] = &[
    ("allow_invaders", ALLOW_INVADERS),
    ("friendly_fire", 0x4_0000),
    ("pvp_teams", 0x2_0000),
    ("pvp", 0x1_0000),
];

/// The separated list of active rule names, `LOBBY_HOST_EFFECTS_NONE` when the session is
/// readable and no rule is on, and `None` when the session cannot be read at all.
///
/// `none` is a claim about the host, so an unreadable session publishes nothing (it made the key
/// flap `allow_invaders` -> `none` on one lobby, writes #21 to #25 of `br-20260915-190211-db2f`).
#[must_use]
pub fn active_effects_value() -> Option<String> {
    let flags = crate::local_invasion_filter::seamless_game_rules();
    let active: Vec<&str> = match flags {
        Ok(flags) => {
            let mut names: Vec<&str> = TABLE
                .iter()
                .filter(|(_, bit)| flags & bit != 0)
                .map(|(name, _)| *name)
                .collect();
            if dried_fingers_latched(flags) {
                names.push(DRIED_FINGERS_NAME);
            }
            names
        }
        Err(_) => {
            say_once(UNREADABLE, flags);
            return None;
        }
    };
    let value = if active.is_empty() {
        crate::lobby_publish::LOBBY_HOST_EFFECTS_NONE.to_owned()
    } else {
        active.join(RULE_NAME_SEPARATOR)
    };
    say_once(&value, flags);
    watch_session_head();
    Some(value)
}

/// What the log calls the no-publish outcome; never reaches the wire.
const UNREADABLE: &str = "nothing";

/// Log any field in the head of the session that moves, for one session object at a time, to find
/// the invader limit the Dried Fingers raises (a solo host goes from one to three). A changed
/// address re-baselines (run `br-20260915-184655-ba0a`: diffing two allocations "moved" all eight
/// qwords), and each field stops being reported after a few moves.
fn watch_session_head() {
    use std::sync::Mutex;
    static LAST: Mutex<Option<(usize, [u64; WINDOW])>> = Mutex::new(None);
    static MOVES: Mutex<[u8; WINDOW]> = Mutex::new([0; WINDOW]);

    let Ok((session, window)) = crate::local_invasion_filter::seamless_session_head() else {
        return;
    };
    let previous = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        last.replace((session, window))
    };
    let (baseline, previous_window) = match previous {
        // A different object, or the first one seen: print whole, reset the move counts.
        Some((baseline, _)) if baseline != session => (Some(baseline), None),
        None => (None, None),
        Some((_, window)) => (None, Some(window)),
    };
    if let Some(previous_window) = previous_window {
        let mut moves = MOVES.lock().unwrap_or_else(|e| e.into_inner());
        let mut moved = Vec::new();
        for (index, (was, now)) in previous_window.iter().zip(window.iter()).enumerate() {
            if was == now {
                continue;
            }
            moves[index] = moves[index].saturating_add(1);
            if moves[index] < FIELD_MOVES_BEFORE_IT_IS_NOISE {
                moved.push(format!("+{:#x} {was:#x} -> {now:#x}", index * 8));
            }
        }
        if !moved.is_empty() {
            crate::standalone_log(format_args!(
                "host-rules: session {session:#x} head moved -- {}",
                moved.join(", ")
            ));
        }
        return;
    }
    *MOVES.lock().unwrap_or_else(|e| e.into_inner()) = [0; WINDOW];
    match baseline {
        Some(baseline) => crate::standalone_log(format_args!(
            "host-rules: session moved {baseline:#x} -> {session:#x}, so the previous window is \
             not comparable and nothing is diffed against it. New head {}",
            render(&window)
        )),
        None => crate::standalone_log(format_args!(
            "host-rules: session {session:#x} head {}",
            render(&window)
        )),
    }
}

/// The window width, as the reader hands it over.
const WINDOW: usize = crate::local_invasion_filter::SESSION_WINDOW_QWORDS;

/// How many times a field may move before it stops being reported.
const FIELD_MOVES_BEFORE_IT_IS_NOISE: u8 = 8;

/// The whole window, for the first line, where there is nothing to diff against.
fn render(window: &[u64; WINDOW]) -> String {
    window
        .iter()
        .enumerate()
        .map(|(index, value)| format!("+{:#x}={value:#x}", index * 8))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Say what `value` means and which bits moved to make it so, once per distinct sentence.
fn say_once(value: &str, flags: Result<u64, &'static str>) {
    use std::sync::Mutex;
    static SAID: Mutex<Option<String>> = Mutex::new(None);
    static LAST: Mutex<Option<u64>> = Mutex::new(None);

    let text = match flags {
        Err(reason) => format!(
            "host-rules: publishing nothing and leaving the key as it stands -- Seamless's \
             session reads as {reason}. Going blind is not the rule being off, and writing \
             `none` here would tell every invader that it was."
        ),
        Ok(flags) => {
            let previous = {
                let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
                last.replace(flags)
            };
            let changed = match previous {
                Some(previous) if previous != flags => {
                    let moved = previous ^ flags;
                    note_flips(moved);
                    format!(" -- changed {}", describe(moved))
                }
                _ => String::new(),
            };
            format!(
                "host-rules: publishing {value} -- session flags {flags:#018x}, set {}{changed}",
                describe(flags)
            )
        }
    };
    // Latch with the flapping bits masked out (`0x8` flips every few ticks on a live host); the
    // full qword is still printed.
    let key = match flags {
        Ok(flags) => format!("{value}|{:#x}", flags & !flapping()),
        Err(_) => text.clone(),
    };
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.as_deref() == Some(key.as_str()) {
        return;
    }
    crate::standalone_log(format_args!("{text}"));
    *said = Some(key);
}

/// How many times a bit may move before the latch stops treating it as news.
const FLIPS_BEFORE_A_BIT_IS_NOISE: u8 = 4;

/// Per-bit flip counts, saturating. Indexed by bit position.
static FLIPS: std::sync::Mutex<[u8; 64]> = std::sync::Mutex::new([0; 64]);

/// Count one transition for every bit in `moved`.
fn note_flips(moved: u64) {
    let mut flips = FLIPS.lock().unwrap_or_else(|e| e.into_inner());
    for (bit, count) in flips.iter_mut().enumerate() {
        if moved & (1u64 << bit) != 0 {
            *count = count.saturating_add(1);
        }
    }
}

/// The mask of bits that have moved often enough to be the engine's rather than the player's.
fn flapping() -> u64 {
    let flips = FLIPS.lock().unwrap_or_else(|e| e.into_inner());
    flips
        .iter()
        .enumerate()
        .filter(|(_, count)| **count >= FLIPS_BEFORE_A_BIT_IS_NOISE)
        .fold(0u64, |mask, (bit, _)| mask | (1u64 << bit))
}

/// Name the bits in `mask`, printing an unmeasured bit bare rather than dropping it.
fn describe(mask: u64) -> String {
    if mask == 0 {
        return "nothing".to_owned();
    }
    let mut parts = Vec::new();
    let mut rest = mask;
    for (name, bit) in MEASURED {
        if rest & bit != 0 {
            parts.push((*name).to_owned());
            rest &= !bit;
        }
    }
    let mut bit = 1u64;
    while bit != 0 {
        if rest & bit != 0 {
            parts.push(format!("{bit:#x}"));
        }
        bit <<= 1;
    }
    parts.join(" ")
}

/// The advertisement lobby this host was on when the Dried Fingers was confirmed used; `None`
/// means the rule is not on.
static LATCHED_ON_LOBBY: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);

/// Whether this host should be advertising the Dried Fingers rule. No lobby declared leaves the
/// latch as it is. `flags == 0` clears it: closing a world keeps the same lobby (run
/// `br-20260915-211626-7d97`: after the Separation Mist the qword read zero while the key kept
/// advertising `dried_fingers`).
fn dried_fingers_latched(flags: u64) -> bool {
    let lobby = current_advertisement_lobby();
    let mut latched = LATCHED_ON_LOBBY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if flags == 0 {
        clear_on_closed_world(&mut latched);
        return false;
    }
    if let Some(lobby) = lobby {
        clear_if_lobby_changed(&mut latched, lobby);
        if confirmed_dried_fingers() && latched.is_none() {
            *latched = Some(lobby);
            crate::standalone_log(format_args!(
                "host-rules: latching {DRIED_FINGERS_NAME} on lobby {lobby:#x} -- the player \
                 confirmed goods row {DRIED_FINGERS_ROW:#x}. It clears when this host declares a \
                 different advertisement lobby, which is the only way Seamless stops honouring it."
            ));
        }
    }
    latched.is_some()
}

/// The lobby this host is advertising on, or `None` when none has been declared (wrapped because
/// `lobby_publish::advertisement_lobby` exists only on Windows).
#[cfg(windows)]
fn current_advertisement_lobby() -> Option<u64> {
    crate::lobby_publish::advertisement_lobby()
}

#[cfg(not(windows))]
fn current_advertisement_lobby() -> Option<u64> {
    None
}

/// Drop the latch because this host stopped hosting (the rulebook read zero).
fn clear_on_closed_world(latched: &mut Option<u64>) {
    let Some(previous) = latched.take() else {
        return;
    };
    crate::standalone_log(format_args!(
        "host-rules: clearing {DRIED_FINGERS_NAME} -- the session rules read zero, so this host \
         has closed the world it was advertising on lobby {previous:#x} and is not hosting."
    ));
}

/// Drop the latch when this host declares a different advertisement lobby.
fn clear_if_lobby_changed(latched: &mut Option<u64>, lobby: u64) {
    let Some(previous) = *latched else {
        return;
    };
    if previous == lobby {
        return;
    }
    *latched = None;
    crate::standalone_log(format_args!(
        "host-rules: clearing {DRIED_FINGERS_NAME} -- the advertisement lobby moved from \
         {previous:#x} to {lobby:#x}, so the rule this host was advertising belongs to a session \
         that is gone."
    ));
}

/// The goods row the local player last confirmed using (the field keeps its last id), or `None`
/// if it was not goods or there is no world, player or readable field. Named so the bounds-popup
/// takeover can tell a finger from no item (run br-20260917-220822-932d armed a search with the
/// player standing still).
#[cfg(windows)]
pub(crate) fn confirmed_goods_row() -> Option<u32> {
    use fromsoftware_shared::FromStatic;
    let world_chr_man = unsafe { eldenring::cs::WorldChrMan::instance() }.ok()?;
    let player = world_chr_man.main_player.as_ref()?;
    let address = player.as_ptr() as usize + CHR_INS_CONFIRMED_USED_GOODS;
    // SAFETY: fault-closed read of one dword inside an object the singleton just handed over; the
    // `ItemId` bit pattern is cast, not interpreted.
    let raw = unsafe { er_game_base::mem::safe_read_i32(address) }? as u32;
    if raw & ITEM_CATEGORY_MASK != ITEM_CATEGORY_GOODS {
        return None;
    }
    Some(raw & !ITEM_CATEGORY_MASK)
}

#[cfg(not(windows))]
pub(crate) fn confirmed_goods_row() -> Option<u32> {
    None
}

#[cfg(windows)]
fn confirmed_dried_fingers() -> bool {
    confirmed_goods_row() == Some(DRIED_FINGERS_ROW)
}

#[cfg(not(windows))]
fn confirmed_dried_fingers() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::{ALLOW_INVADERS, MEASURED, RULE_NAME_SEPARATOR, TABLE, describe};

    #[test]
    fn the_measured_masks_are_the_ones_read_out_of_the_toggle_actions() {
        let by_name = |want: &str| {
            MEASURED
                .iter()
                .find(|(name, _)| *name == want)
                .unwrap_or_else(|| panic!("`{want}` is one of the masks this module names"))
                .1
        };
        assert_eq!(by_name("pvp"), 0x1_0000, "ersc+0x25a8c");
        assert_eq!(by_name("pvp_teams"), 0x2_0000, "ersc+0x25c0c");
        assert_eq!(by_name("friendly_fire"), 0x4_0000, "ersc+0x25d8c");
        assert_eq!(
            ALLOW_INVADERS, 0x10_0000,
            "set with allow_invaders = 1 on br-20260915-183757-9c51, never set with it 0 on \
             br-20260915-184252-7424"
        );
    }

    #[test]
    fn every_published_name_survives_the_wire() {
        assert!(!TABLE.is_empty(), "an empty table publishes nothing at all");
        for (name, bit) in TABLE {
            assert!(!name.is_empty());
            assert!(
                !name.contains(RULE_NAME_SEPARATOR),
                "`{name}` would split the joined value"
            );
            assert_eq!(*name, name.to_lowercase(), "`{name}` must be lowercase");
            assert_ne!(
                *name,
                crate::lobby_publish::LOBBY_HOST_EFFECTS_NONE,
                "a rule named `none` is indistinguishable from no rules"
            );
            assert_eq!(bit.count_ones(), 1, "`{name}` must name one bit");
        }
    }

    /// Two bits were wrongly published as the Dried Fingers (`0x80000`, `0x100000`).
    #[test]
    fn no_bit_is_published_as_the_dried_fingers_rule() {
        assert!(
            !TABLE.iter().any(|(name, _)| name.contains("dried")),
            "the item's bit is not known, and a guess reads as a measurement from the lobby"
        );
        for (name, _) in MEASURED {
            assert!(
                !name.ends_with('?'),
                "`{name}` is a candidate, and candidates are not published or named as rules"
            );
        }
    }

    #[test]
    fn an_unknown_bit_is_printed_rather_than_dropped() {
        assert_eq!(describe(0), "nothing");
        assert_eq!(describe(0x1_0000), "pvp");
        assert_eq!(describe(ALLOW_INVADERS), "allow_invaders");
        assert_eq!(describe(0x100), "0x100");
        assert_eq!(describe(0x1_0000 | 0x100), "pvp 0x100");
    }
}
