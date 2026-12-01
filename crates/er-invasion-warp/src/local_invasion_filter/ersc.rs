//! ERSC entry points, session-object layout and state codes -- one [`Abi`] per Seamless Co-op
//! build, chosen at runtime by byte-checking the module that is actually loaded.
//!
//! `ersc.dll` is third-party and updates move every address and field, so they live in an [`Abi`]
//! record that [`super::resolve_ersc_abi`] selects by fingerprint. [`SUPPORTED`] holds exactly one
//! entry by product decision: the latest Seamless Co-op only; the next build replaces it.
//!
//! # How each address here was identified
//!
//! Not by a byte match alone. Every one is reproducible with `scripts/ersc-disas.py` against the
//! installed DLL, read in place.
//!
//! | | RVA | what identifies it |
//! |---|---|---|
//! | `show` | `0x241a0` | unique masked-body match; `.pdata` index 301; function size `0xa0a` |
//! | invade action | `0x25850` | `.pdata` index 319, on a shift that holds unbroken over 78 consecutive functions; the only action of its shape writing `0xe`, at `0x25886`, out of 4903 functions |
//! | cancel action | `0x258d0` | unique masked-body match, and `.pdata` index 320 on that same shift, and size `0x64` |
//! | `BuildLobbyKey` | `0xad6e0` | `.pdata` index 1782, size `0x2d1`; loads the SHA-256 IV and a 32-byte `.rdata` salt `0x23` bytes apart; its two callers sit in one function that calls it twice `0xaf` apart; its opening decodes to `movzx edx,[rcx+CTX]; shr edx,2; and edx,1` |
//!
//! Those are the v2.0.0 numbers and the v2.0.0 evidence. Each later build was carried from the one
//! before it by a unique match on the sizes of the nine neighbouring `.pdata` entries, then a body
//! compared instruction by instruction with relocations taken out
//! (`scripts/ersc-disas.py pdatamatch` and `bodydiff`, `--build <old> --to <new>`):
//!
//! | | v2.0.2 | v2.0.3 | `.pdata` index | body |
//! |---|---|---|---|---|
//! | `show` | `0x241c0` | `0x241c0` | 301 | identical, 541 instructions |
//! | invade action | `0x25870` | `0x25870` | 319 | identical but for the lock's rel32 |
//! | cancel action | `0x258f0` | `0x258f0` | 320 | identical but for the lock's rel32 |
//! | leave-world action | `0x259f0` | `0x259f0` | 322 | identical but for the lock's rel32 |
//! | `BuildLobbyKey` | `0xaec50` | `0xb0180` | 1801 -> 1812 | identical, 181 instructions |
//! | item handler | `0x93960` | `0x94e40` | 1459 -> 1469 | identical but for two message ids, `+1` each |
//!
//! Method notes for the next re-pin:
//!
//! * A masked body signature can miss a function that has not moved: the compiler inverted the
//!   invade action's idle guard (`je <continue>` became `jne <return>`), and the opcode byte at
//!   offset 21 differs, which a masked search keeps.
//! * A unique prologue hit is a code shape, not a function: `BuildLobbyKey`'s 19-byte prologue
//!   matched only `0x1a6d0` (also a `0x148` frame, `.pdata` index 193, 1589 entries away).
//!
//! The mutex, the guard and the state field move as one block (`guard = mutex+0x4c`,
//! `state = mutex+0x50`). The state enum renumbers wholesale: the seven distinct values written by
//! `mov dword [reg+STATE], imm32` all moved `+1` last time, idle included, so carrying a code
//! across a build unchanged is the dangerous option.
//!
// Every `*_PROLOGUE` below is assembled from named `iced-x86` instructions by this crate's
// `build.rs`, which checks each against a real copy of the build it describes (located by the
// Seamless version string inside the file). One wrong hand-typed byte fails closed silently.
include!(concat!(env!("OUT_DIR"), "/generated_ersc_prologues.rs"));

/// Everything a Seamless build's ABI consists of, in one record: address, layout and codes travel
/// together, since a new address with old field offsets would write the wrong fields of a live
/// session.
pub struct Abi {
    /// Human-readable build name, for the log line that says which one was recognised.
    pub version: &'static str,
    /// `show(void* OSM, int groupId)` -- the option-menu builder. Read to learn OSM, and the
    /// one function in Seamless this module hooks.
    pub show_rva: usize,
    /// The "Invade world" option action. Reads `rcx` only.
    pub invade_action_rva: usize,
    /// The "Cancel search" option action. Reads `rcx` only.
    pub cancel_action_rva: usize,
    /// `OPTIONSELECT_LEAVEWORLD`'s action -- see [`V203_LEAVE_WORLD_ACTION_RVA`].
    pub leave_world_action_rva: usize,
    /// `BuildLobbyKey(ctx, std::string* out)` -- produces the `lobby_key` string. Seamless's
    /// lobby-list query carries exactly two match terms, `lobby_type ==
    /// "yknx3_seamless_master_lobby"` and `lobby_key == <this>` (`k_ELobbyComparisonEqual`); an
    /// exhaustive decode of the XOR-obfuscated string idiom across every plaintext function finds
    /// no other key (no map, block, region or radius). Different keys never see each other.
    ///
    /// [`LOBBY_KEY_HEX_LEN`] lowercase hex: a SHA-256 digest from an IV in `.rdata` and a 32-byte
    /// salt Seamless rotates on release (2026-09-06: no two of the last three builds share one).
    /// Re-derivation is jittered, so compare the key live when the offers arrived.
    pub build_lobby_key_rva: usize,
    /// Seamless's item handler -- see [`V203_ITEM_HANDLER_RVA`]. Never called by this module; its
    /// address is used as a search needle to find the owner object without opening a dialog.
    pub item_handler_rva: usize,
    /// Where the item handler reads its owner from the object its closure captured -- see
    /// [`V203_ITEM_HANDLER_OWNER_OFFSET`]. The owner-to-session hop is [`NEXT_OBJECT_OFFSET`].
    pub item_handler_owner_offset: usize,
    pub show_prologue: &'static [u8],
    /// Also the one-shot version DISCRIMINATOR -- see [`SUPPORTED`].
    pub invade_prologue: &'static [u8],
    /// Prologue for [`Abi::cancel_action_rva`] (nothing hooks the cancel action).
    pub cancel_prologue: &'static [u8],
    /// Prologue for [`Abi::leave_world_action_rva`].
    pub leave_world_prologue: &'static [u8],
    pub build_lobby_key_prologue: &'static [u8],
    /// Session state, the field every option action writes.
    pub session_state_offset: usize,
    /// The dword at `session+0x14c`, which every option action compares against
    /// [`SESSION_GUARD_POISON`]. Not a Seamless field: the `std::mutex` each action locks occupies
    /// `session+0x100..0x150`, so this is `mutex+0x4c`, MSVC's `_Count`, and the comparison is
    /// `_Verify_ownership_levels` inlined into `_Mutex_base::lock()` (read out of `_Mtx_unlock` at
    /// `ersc+0xf9830`, which decrements it and at zero writes `-1` to `+0x48`). On a non-recursive
    /// mutex it never exceeds 1; `local_invasion_filter::lock_report` checks the mutex itself.
    pub session_guard_offset: usize,
    /// Idle: the state a cancelled search settles back to, and the state `invade` requires.
    pub state_idle: u32,
    /// The state the "Invade world" action writes, at the only site in the unpacked `.text` that
    /// puts this value in the field.
    pub state_searching: u32,
    /// The state "Cancel search" writes; seven sites write it, so it is a trace label, not a
    /// user-cancel signal.
    pub state_cancelling: u32,
    /// The first state past the fast-fail path, the restart backoff's progress marker (see
    /// `note_attempt_progress`). `INFERRED`: measured on the preceding build and carried across the
    /// enum-wide `+1`, not read out of an instruction.
    pub state_offer_received: u32,
    /// In an invasion: the state after the join completes, which `identifies_a_session` keeps
    /// accepting for a held pointer. Post-renumber (`0x16` did not exist under v1.9.9; live runs
    /// `br-20260910-003946-b9b0` and `br-20260910-042516-3b5d` on v2.0.1). Every reading is
    /// invader-side (`capture_osm`); a host being invaded has no oracle.
    pub state_in_world: u32,
}

/// Every Seamless build this module knows how to drive: the latest one. Exactly one must match;
/// the "two matched" arm guards the next re-pin. The invade action discriminates, not `show`
/// (byte-identical across the last update, and hooked); `super::resolve_ersc_abi` caches its
/// answer before any observer is installed on the invade action, so the fingerprint is always
/// taken on Seamless's own bytes.
pub const SUPPORTED: &[Abi] = &[Abi {
    // The generated constant, never a literal beside re-pinned addresses.
    version: SUPPORTED_VERSION,
    show_rva: V203_SHOW_RVA,
    invade_action_rva: V203_INVADE_ACTION_RVA,
    cancel_action_rva: V203_CANCEL_ACTION_RVA,
    leave_world_action_rva: V203_LEAVE_WORLD_ACTION_RVA,
    build_lobby_key_rva: V203_BUILD_LOBBY_KEY_RVA,
    item_handler_rva: V203_ITEM_HANDLER_RVA,
    item_handler_owner_offset: V203_ITEM_HANDLER_OWNER_OFFSET,
    show_prologue: V203_SHOW_PROLOGUE,
    invade_prologue: V203_INVADE_PROLOGUE,
    cancel_prologue: V203_CANCEL_PROLOGUE,
    leave_world_prologue: V203_LEAVE_WORLD_PROLOGUE,
    build_lobby_key_prologue: V203_BUILD_LOBBY_KEY_PROLOGUE,
    session_state_offset: V203_SESSION_STATE_OFFSET,
    session_guard_offset: V203_SESSION_GUARD_OFFSET,
    state_idle: 0x01,
    state_searching: 0x0e,
    state_cancelling: 0x23,
    state_offer_received: 0x13,
    state_in_world: 0x16,
}];

// Named constants, not table literals: `scripts/check-expression-constants.py` gates `const`
// declarations whose name carries `RVA`. The version prefix makes a re-pin a new set of names.

/// Seamless v2.0.3, the supported build. See this module's docs for what identifies each one.
pub const V203_SHOW_RVA: usize = 0x2_41c0;
pub const V203_INVADE_ACTION_RVA: usize = 0x2_5870;
pub const V203_CANCEL_ACTION_RVA: usize = 0x2_58f0;
/// `OPTIONSELECT_LEAVEWORLD` -- menu 3's only row. Its hide predicate `ersc+0x26ac0` is
/// `hide = (state == 1)`, so it is drawn in every state but idle, including `0x16` where Cancel's
/// `ersc+0x26b40` hides. The `0x64`-byte action does what cancel does: lock `session+0x100`, check
/// the recursion count, write `0x23` to `session+0x150`, unlock.
pub const V203_LEAVE_WORLD_ACTION_RVA: usize = 0x2_59f0;
pub const V203_BUILD_LOBBY_KEY_RVA: usize = 0xb_0180;
/// Seamless's own item handler, never called here: a search needle for the owner object, which
/// otherwise is learned only when `show` runs. The handler is registered (v2.0.3: the `lea` at
/// `ersc+0x7e925`, v2.0.2 `ersc+0x7d445`) as a `0x40`-byte heap closure filled in as `{vtable, captured object, this
/// function, .., pointer to itself}` -- so the function pointer sits one qword after the captured
/// object, and nothing else in the process writes that value. The handler's own first
/// instructions say what the captured object is for: `owner = [captured +
/// V203_ITEM_HANDLER_OWNER_OFFSET]`, then `session = [owner + NEXT_OBJECT_OFFSET]`.
///
/// Measured live on run `br-20260917-024109-9973` (v2.0.1) across 1019 regions and 4285 MB: exactly one
/// hit, resolving `captured 0x469af3a0 -> owner 0x469ad518 -> session 0x469ac930` reading state
/// `0x1` idle. The pair cross-checks against a different process -- run `br-20260916-100817-3fe0`
/// recorded `OSM=0x469ad518` and `session=0x469ac930` from `show` itself.
pub const V203_ITEM_HANDLER_RVA: usize = 0x9_4e40;
/// The item handler's captured-object-to-owner hop. v2.0.3 reads `mov rsi,[rcx+0x60]` at
/// `ersc+0x94e5b`, as v2.0.2 did at `ersc+0x9397b`; v2.0.1 read `[rcx+0x58]` at `ersc+0x9283b`, and
/// the handler's other read of the object moved `+0xc0` -> `+0xd0` with it. The registering code
/// still reads `add rbx,[rsi+0x60]` (v2.0.3 `ersc+0x7e8fb`) and builds the same `0x40`-byte
/// closure. Run `br-20261027-160220-2e56`: one closure whose `+0x60` is the logged menu object and
/// `+0x60+0x58` its session.
pub const V203_ITEM_HANDLER_OWNER_OFFSET: usize = 0x60;
pub const V203_SESSION_STATE_OFFSET: usize = 0x150;
pub const V203_SESSION_GUARD_OFFSET: usize = 0x14c;

/// `LOBBY_KEY_HEX_LEN` lowercase hex characters: a SHA-256 digest, so 32 bytes rendered as 64
/// characters. The digest width, so it survives an update; the SHA-256 IV has not moved.
pub const LOBBY_KEY_HEX_LEN: usize = 64;
/// MSVC `std::string`: `{ union { char buf[16]; char* ptr; }; size_t size; size_t capacity; }`.
/// A capacity of 16 or more means the bytes are on the heap and the first field is a pointer --
/// which is always the case here, because a 64-character value cannot fit the inline buffer.
pub const STD_STRING_SIZE_OFFSET: usize = 0x10;
pub const STD_STRING_CAPACITY_OFFSET: usize = 0x18;
pub const STD_STRING_HEAP_CAPACITY: usize = 0x10;

/// `OSM+0x58` is the session object: every option action that touches the session opens
/// `mov rdi,[rcx+0x58]` (`ersc+0x2a1e0` registers about twenty actions across eleven menu groups;
/// five use the mutex-and-guard idiom).
///
/// No `.data` singleton holds OSM: the only `.data` global loaded and dereferenced at `+0x58` is
/// `ersc+0x21b228`, read at 121 sites, written by two adjacent CRT-shaped setters and non-zero in
/// the file (a locale/allocator global). The `seamless` tag lives inside longer strings
/// (`seamless buddy system`, source paths), so there is no constructor to trace either.
pub const NEXT_OBJECT_OFFSET: usize = 0x58;
/// OSM carries the ASCII tag `seamless` here (measured live 2026-08-04); a diagnostic only.
pub const OSM_TAG_OFFSET: usize = 0x68;
pub const OSM_TAG: &[u8] = b"seamless";

/// `OSM+0x50` -- Seamless's own message repository, the `{id -> text}` maps its locale file fills.
///
/// Read out of `ersc+0x25a50`, the plaintext function that announces `YKNX3_INFORMTOGGLEPVP`:
/// `mov rcx,[rsi+0x50]; mov edx,<id>; lea r8,[rsp+0x40]; call 0x180025020`, with `rsi` holding
/// OSM. `ersc+0x25020` is the formatter, `(repository, id, args)`, and it returns null for an id
/// the maps do not hold -- `ersc+0x250d8` is a plain `xor edi,edi; ret`. Its caller tests the
/// result at `ersc+0x25ac6` and jumps past the display call, so declining to format a message is
/// Seamless's own way of not showing one.
///
/// Those addresses are v2.0.0's. In v2.0.3 the same function is `ersc+0x25a70` and still reads
/// `[rsi+0x50]` for the repository, calls `[rsi+0xc0]` for the allocator and `[rsi+0x88]` to
/// display, with `rsi` holding OSM; its body differs from v2.0.2's only in the message id (`+1`,
/// see [`YKNX3_BREAKIN_FAILED_MESSAGE_ID`]) and a per-player flag read `+0x198` -> `+0x1a0` on a
/// different object.
pub const MOD_MESSAGE_REPOSITORY_OFFSET: usize = 0x50;
/// `OSM+0x88` -- the function pointer Seamless calls to put one of its own messages on screen.
///
/// Called as `(0, 0, MenuString*, 0)` at `ersc+0x25b15`. The `MenuString` is a stack local whose
/// `+0x00` is the formatted wide text, `+0x08` the allocator fetched through
/// [`MENU_STRING_ALLOCATOR_SEAM_OFFSET`], `+0x10` a sixteen-byte inline buffer, `+0x20` a length
/// of zero and `+0x28` a capacity of seven -- the same shape the game's own
/// `GetGR_System_Message` fills in and hands to `showPopupMenu`.
///
/// Seamless resolves these seams by pattern scan at init, so whose function it is is read from a
/// live game (`menu_seams`, with the siblings at `+0xa8`, `+0xb0` and `+0xb8`).
pub const MESSAGE_DISPLAY_SEAM_OFFSET: usize = 0x88;
/// `OSM+0xc0` -- a no-argument getter called immediately before the display, whose result goes in
/// the `MenuString`'s allocator field. An allocator getter, then, not a menu function.
pub const MENU_STRING_ALLOCATOR_SEAM_OFFSET: usize = 0xc0;
/// `YKNX3_BREAKINFAILED`: the notice a search that found nothing ends on, which the player reads
/// as "Failed to invade session:" followed by "No sessions found".
///
/// Decoded from Seamless's own registration table at `ersc+0x47400..0x49b00`, which builds one
/// `{u32 id, std::string key}` record per locale key. The record at `ersc+0x48b82` carries this
/// id, and the key beside it is the nineteen bytes at `ersc+0x1e1fe6`, `YKNX3_BREAKINFAILED`. The
/// substituted reason is the literal at `ersc+0x1e13e0`.
///
/// The ids are assigned in table order, so a key added upstream renumbers everything after it.
/// v2.0.3 inserted one new key at the top of the `0x6fff43c8` block, and every id from there on
/// moved `+1`: v2.0.2 registered `{0x6fff43d9, YKNX3_BREAKINFAILED}` (the `mov dword [rbp+0x100]`
/// at `ersc+0x4952c`, key loaded from `ersc+0x1e42c6`), while v2.0.3 registers
/// `{0x6fff43d9, YKNX3_JOININGFAILED}` and `{0x6fff43da, YKNX3_BREAKINFAILED}` (the store at
/// `ersc+0x4a342`, key loaded at `ersc+0x4a3a5` from `ersc+0x1e632e`). The same `+1` shows in
/// every `mov edx, 0x6fff....` the item handler and the option actions pass to the formatter. A
/// re-pin that carries this id unchanged names the message before it.
///
/// The wording comes from the player-editable `SeamlessCoop/locale/english.json`, so this id is
/// the only stable handle on the message.
pub const YKNX3_BREAKIN_FAILED_MESSAGE_ID: u32 = 0x6fff_43da;
/// `INT_MAX`, the bound MSVC's `_Verify_ownership_levels` compares the guard field against (see
/// [`Abi::session_guard_offset`]). Mirrored as parity with the callee; it needs 2^31 nested locks.
pub const SESSION_GUARD_POISON: u32 = 0x7fff_ffff;
/// The highest plausible session state, used to reject a pointer that is not a session at all.
/// Comfortably above the largest code the build writes (`0x24`).
pub const SESSION_STATE_MAX: u32 = 0xff;

#[cfg(test)]
mod tests {
    use super::{
        SESSION_GUARD_POISON, V203_CANCEL_PROLOGUE, V203_SESSION_GUARD_OFFSET,
        V203_SESSION_STATE_OFFSET,
    };

    /// Find `pattern` in `haystack` and answer the little-endian dword at `at` past its start.
    fn dword_after(haystack: &[u8], pattern: &[u8], at: usize) -> Option<u32> {
        haystack
            .windows(pattern.len())
            .position(|w| w == pattern)
            .map(|index| {
                let start = index + at;
                u32::from_le_bytes([
                    haystack[start],
                    haystack[start + 1],
                    haystack[start + 2],
                    haystack[start + 3],
                ])
            })
    }

    /// The two offsets this module drives Seamless through are the ones the cancel action's own
    /// generated pin addresses, and the sentinel is the one it compares, so a re-pin cannot leave
    /// the hand-typed constants describing the previous build. The pin carries `cmp dword [rdi+<guard>], 0x7fffffff` as `81 bf <off32> ff ff ff 7f` and
    /// `mov dword [rdi+<state>], 0x23` as `c7 87 <off32> 23 00 00 00`, so both are recoverable
    /// from the bytes themselves.
    #[test]
    fn the_guard_and_state_offsets_are_the_ones_the_cancel_action_addresses() {
        let compare = dword_after(V203_CANCEL_PROLOGUE, &[0x81, 0xbf], 2)
            .expect("the pin carries the guard comparison");
        assert_eq!(compare as usize, V203_SESSION_GUARD_OFFSET);
        let sentinel = dword_after(V203_CANCEL_PROLOGUE, &[0x81, 0xbf], 6)
            .expect("the pin carries the sentinel");
        assert_eq!(sentinel, SESSION_GUARD_POISON);
        let write = dword_after(V203_CANCEL_PROLOGUE, &[0xc7, 0x87], 2)
            .expect("the pin carries the state write");
        assert_eq!(write as usize, V203_SESSION_STATE_OFFSET);
    }
}
