//! Is this address a sound place to write into the running image?
//!
//! `er_game_base::game_build::resolve_detour_address` answers "may a detour go at this constant"
//! (2.7.2.0 build, rva on the detour allowlist). An address found by scanning the running image (an
//! AOB hit, a function pointer from a live vtable) is already correct for the build and has no
//! allowlist row, so it is checked against the running image's own `.pdata` exception directory,
//! the table the OS binary-searches on every unwind. A wrong absolute address is as fatal as a
//! stale one: five bytes written mid-function corrupt the image with no error.
//!
//! * `Entry`: `.pdata` declares a function start here. Hook it.
//! * `Leaf`: no `.pdata` record covers it. The x64 ABI lets a function that allocates no stack and
//!   calls nothing omit unwind data, so the game's small getters and `jmp` thunks have none
//!   (`ONLINE_DISABLE_RVA`, 2.7.2.0 `0x67b330`, is one). Hook it.
//! * `MidFunction`: inside another function's declared extent. Refuse.
//!
//! Mid-function addresses are the case worth catching because they pass similarity checks:
//! `scripts/classify-entry-kind.py`, this check's offline twin, records six that scored `IDENTICAL`
//! over 20-94 instructions in the 1.16.2 -> 1.17 address map of 2026-08-30; 1.16.2 `0x140aec480`
//! scored `IDENTICAL 1.000` over 56 instructions and is `+0x360` inside `0x140aec120..0x140aec567`.
//! On 1.17 at their unchanged 1.16.2 RVAs, the four stub targets `0x67a030`, `0xe56310`,
//! `0x24129b0` and `0x240f490` were all mid-function, and three of the four opened with a byte that
//! passed their caller's one-byte check (`0x40`/`0x48`/`0x4c` are REX prefixes).

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::hook_log;

/// MinHook overwrites the first five bytes of its target with a `jmp rel32`.
pub const DETOUR_PATCH_BYTES: u32 = 5;

/// DOS header field holding the file offset of the PE header (`e_lfanew`).
const DOS_PE_OFFSET_FIELD: usize = 0x3c;
/// The four bytes that begin the PE header.
const PE_SIGNATURE: [u8; 4] = *b"PE\0\0";
/// COFF header field `SizeOfOptionalHeader`, at `pe + 20`.
const COFF_OPTIONAL_HEADER_SIZE_FIELD: usize = 20;
/// The optional header begins at `pe + 24` (4 signature + 20 COFF).
const OPTIONAL_HEADER_OFFSET: usize = 24;
/// `IMAGE_NT_OPTIONAL_HDR64_MAGIC`. The game is PE32+; the PE32 layout is handled too.
const PE32PLUS_MAGIC: u16 = 0x20b;
/// Bytes from the start of a PE32+ optional header to its data directory array.
const DATA_DIRECTORY_OFFSET_PE64: usize = 112;
/// The same, for a PE32 optional header.
const DATA_DIRECTORY_OFFSET_PE32: usize = 96;
/// `IMAGE_DIRECTORY_ENTRY_EXCEPTION` -- the `.pdata` function table.
const EXCEPTION_DIRECTORY_INDEX: usize = 3;
/// Each data directory entry is `{ VirtualAddress: u32, Size: u32 }`.
const DATA_DIRECTORY_ENTRY_LEN: usize = 8;
/// `RUNTIME_FUNCTION` on x64: `{ BeginAddress, EndAddress, UnwindInfoAddress }`, all `u32`.
const RUNTIME_FUNCTION_LEN: usize = 12;
/// A larger function table is a misparsed header. 1.16.2 declares 235,823 functions and 1.17
/// 235,863, so this is an order of magnitude of headroom.
const MAX_PLAUSIBLE_FUNCTIONS: usize = 4_000_000;
/// Alignment padding the linker writes between functions (`int3`).
const INT3_PADDING: u8 = 0xcc;
/// How many opening bytes are read to tell code from padding.
const OPENING_BYTES: usize = 8;
/// Lower bound of the `.text` sanity window, and the smallest sensible RVA.
const FIRST_SECTION_RVA: usize = 0x1000;

/// What the running image's own `.pdata` says about an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// `.pdata` declares a function start here, spanning `extent` bytes.
    Entry { extent: u32 },
    /// No `.pdata` record covers this address: an x64 leaf, or padding. `room` is the distance to
    /// the next declared function start (`u32::MAX` when there is none after it).
    Leaf { room: u32 },
    /// Inside another function's declared extent. Never a write site.
    MidFunction { begin: u32, end: u32 },
}

/// Why an address was refused as a write site, one variant per thing a reader can act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The address is zero. A refused RVA resolves to `0`, and it is the caller's job to notice.
    Null,
    /// Outside the running game image's `.text`, so the game's function table cannot audit it.
    OutsideText,
    /// The opening bytes could not be read, so nothing is known about them.
    Unreadable,
    /// The site opens with alignment padding rather than code.
    Padding(u8),
    /// Inside `begin..end`, which some other function declares as its body.
    MidFunction { begin: u32, end: u32 },
    /// Fewer than `needed` bytes belong to this site, so the write would run into its neighbour.
    TooShort { room: u32, needed: u32 },
    /// The image's exception directory could not be parsed, so the question cannot be asked.
    NoFunctionTable,
    /// The entry opens with Arxan's `jmp rel32`. Writing here would destroy the jump; the detour
    /// belongs on `target`, which [`follow_arxan_stub`] resolves.
    ArxanStub { target: usize },
}

impl Refusal {
    /// One clause naming what was found, for the tail of a refusal line.
    pub fn describe(self) -> String {
        match self {
            Refusal::Null => "the address is 0".to_string(),
            Refusal::OutsideText => {
                "it is outside the running game image's .text, so the game's own function table \
                 cannot say what lives there"
                    .to_string()
            }
            Refusal::Unreadable => "its opening bytes could not be read".to_string(),
            Refusal::Padding(byte) => {
                format!("it opens with 0x{byte:02x} alignment padding, not code")
            }
            Refusal::MidFunction { begin, end } => format!(
                "it is INSIDE the function the image declares at rva 0x{begin:x}..0x{end:x}, not a \
                 function entry -- writing here would land in the middle of a live body"
            ),
            Refusal::TooShort { room, needed } => {
                format!("only 0x{room:x} bytes belong to this site and the write needs {needed}")
            }
            Refusal::ArxanStub { target } => format!(
                "it opens with Arxan's jmp rel32 to 0x{target:x}, so the image's code is not here \
                 -- detour the body at that address instead, via follow_arxan_stub"
            ),
            Refusal::NoFunctionTable => {
                "the running image's exception directory could not be parsed, so its function \
                 boundaries are unknown"
                    .to_string()
            }
        }
    }
}

/// Where an RVA falls in a sorted `.pdata` table.
///
/// `record(i)` yields the `i`th `(begin, end)` pair, `None` if unreadable. The table is sorted by
/// `begin` by format requirement (the OS binary-searches it); verified on both images: 235,823 /
/// 235,863 records, zero out-of-order, zero all-zero. Pure, so it is testable on the host.
pub(crate) fn classify(
    rva: u32,
    records: usize,
    mut record: impl FnMut(usize) -> Option<(u32, u32)>,
) -> Option<EntryKind> {
    if records == 0 || records > MAX_PLAUSIBLE_FUNCTIONS {
        return None;
    }
    // Last record whose `begin` is at or below `rva`; `low` ends as the index of the first record
    // strictly after it, which is also the neighbour a leaf's room is measured against.
    let mut low = 0usize;
    let mut high = records;
    let mut at_or_below = None;
    while low < high {
        let mid = low + (high - low) / 2;
        let (begin, end) = record(mid)?;
        if begin <= rva {
            at_or_below = Some((begin, end));
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    match at_or_below {
        Some((begin, end)) if begin == rva => Some(EntryKind::Entry {
            extent: end.saturating_sub(begin),
        }),
        Some((begin, end)) if rva < end => Some(EntryKind::MidFunction { begin, end }),
        // Either past the end of the record below it, or before the first record: no unwind data
        // covers this address.
        _ => {
            let room = match low < records {
                true => record(low)?.0.saturating_sub(rva),
                false => u32::MAX,
            };
            Some(EntryKind::Leaf { room })
        }
    }
}

/// May `needed` bytes be written at a site that classified as `kind` and opens with `opening`?
/// Pure, so the policy is asserted on the host.
pub(crate) fn judge(kind: EntryKind, opening: &[u8], needed: u32) -> Result<(), Refusal> {
    if opening.first() == Some(&INT3_PADDING) {
        return Err(Refusal::Padding(INT3_PADDING));
    }
    if !opening.is_empty() && opening.iter().all(|byte| *byte == 0) {
        return Err(Refusal::Padding(0));
    }
    match kind {
        EntryKind::MidFunction { begin, end } => Err(Refusal::MidFunction { begin, end }),
        EntryKind::Entry { extent } if extent < needed => Err(Refusal::TooShort {
            room: extent,
            needed,
        }),
        EntryKind::Leaf { room } if room < needed => Err(Refusal::TooShort { room, needed }),
        EntryKind::Entry { .. } | EntryKind::Leaf { .. } => Ok(()),
    }
}

/// Read a little-endian `u32` from the running process, fault-safe.
#[cfg(windows)]
fn read_u32(address: usize) -> Option<u32> {
    let mut raw = [0u8; 4];
    match unsafe { er_game_base::mem::read_bytes(address, &mut raw) } {
        true => Some(u32::from_le_bytes(raw)),
        false => None,
    }
}

/// Read a little-endian `u16` from the running process, fault-safe.
#[cfg(windows)]
fn read_u16(address: usize) -> Option<u16> {
    let mut raw = [0u8; 2];
    match unsafe { er_game_base::mem::read_bytes(address, &mut raw) } {
        true => Some(u16::from_le_bytes(raw)),
        false => None,
    }
}

/// The running game image's function table as `(address of record 0, record count)`, parsed from
/// the mapped headers rather than a file.
#[cfg(windows)]
fn function_table() -> Option<(usize, usize)> {
    let base = er_game_base::mem::game_module_base().ok()?;
    let pe = base + read_u32(base + DOS_PE_OFFSET_FIELD)? as usize;
    let mut signature = [0u8; PE_SIGNATURE.len()];
    if !unsafe { er_game_base::mem::read_bytes(pe, &mut signature) } || signature != PE_SIGNATURE {
        return None;
    }
    let optional = pe + OPTIONAL_HEADER_OFFSET;
    let optional_size = read_u16(pe + COFF_OPTIONAL_HEADER_SIZE_FIELD)? as usize;
    let directories = match read_u16(optional)? {
        PE32PLUS_MAGIC => DATA_DIRECTORY_OFFSET_PE64,
        _ => DATA_DIRECTORY_OFFSET_PE32,
    };
    // The directory array must lie inside the optional header the COFF header declares.
    let entry = directories + EXCEPTION_DIRECTORY_INDEX * DATA_DIRECTORY_ENTRY_LEN;
    if entry + DATA_DIRECTORY_ENTRY_LEN > optional_size {
        return None;
    }
    let table_rva = read_u32(optional + entry)? as usize;
    let table_size = read_u32(optional + entry + 4)? as usize;
    if table_rva < FIRST_SECTION_RVA || table_size < RUNTIME_FUNCTION_LEN {
        return None;
    }
    Some((base + table_rva, table_size / RUNTIME_FUNCTION_LEN))
}

/// [`classify`] against the running image's `.pdata`.
#[cfg(windows)]
fn classify_live(address: usize) -> Result<EntryKind, Refusal> {
    let base = er_game_base::mem::game_module_base().map_err(|_| Refusal::NoFunctionTable)?;
    let (table, records) = function_table().ok_or(Refusal::NoFunctionTable)?;
    let rva = (address - base) as u32;
    let record = |index: usize| -> Option<(u32, u32)> {
        let mut raw = [0u8; RUNTIME_FUNCTION_LEN];
        if !unsafe { er_game_base::mem::read_bytes(table + index * RUNTIME_FUNCTION_LEN, &mut raw) }
        {
            return None;
        }
        Some((
            u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
            u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]),
        ))
    };
    classify(rva, records, record).ok_or(Refusal::NoFunctionTable)
}

/// Cap on refusal lines from this module (one session recorded 339,764 refusals of a single
/// address; see `scripts/check-no-rva-zero.py`).
const MAX_REFUSAL_LINES: usize = 12;
static REFUSAL_LINES: AtomicUsize = AtomicUsize::new(0);

/// Log a refusal; after the cap, one line marks where the log went quiet.
fn log_refusal(what: &str, address: usize, refusal: Refusal) {
    let seen = REFUSAL_LINES.fetch_add(1, Ordering::Relaxed);
    if seen < MAX_REFUSAL_LINES {
        hook_log(format_args!(
            "SITE REFUSED ({what}): 0x{address:x} -- {}",
            refusal.describe()
        ));
    } else if seen == MAX_REFUSAL_LINES {
        hook_log(format_args!(
            "SITE REFUSED: {MAX_REFUSAL_LINES} refusals logged; further ones are suppressed"
        ));
    }
}

/// Is `address` a place this process may write `needed` bytes of code?
///
/// The address must already be correct for the running build; this asks only what the running
/// image's function table can say. Refusals are logged (bounded) naming the failed check.
#[cfg(windows)]
pub(crate) fn write_site_is_sound(address: usize, needed: u32, what: &str) -> bool {
    match audit_write_site(address, needed, what) {
        Ok(kind) => {
            hook_log(format_args!(
                "SITE OK ({what}): 0x{address:x} is {kind:?} in the running image's own function \
                 table; {needed} bytes may be written here"
            ));
            true
        }
        Err(refusal) => {
            log_refusal(what, address, refusal);
            false
        }
    }
}

/// [`write_site_is_sound`], as a `Result` so the checks read in order and each names itself.
#[cfg(windows)]
fn audit_write_site(address: usize, needed: u32, _what: &str) -> Result<EntryKind, Refusal> {
    if address == 0 {
        return Err(Refusal::Null);
    }
    // `.text` rather than the whole image: an address in `.data` or `.rdata` decodes as
    // instructions just as happily and is never a function entry.
    let (text_start, text_len) =
        er_game_base::mem::module_text_range().ok_or(Refusal::OutsideText)?;
    if address < text_start || address >= text_start + text_len {
        return Err(Refusal::OutsideText);
    }
    let mut opening = [0u8; OPENING_BYTES];
    if !unsafe { er_game_base::mem::read_bytes(address, &mut opening) } {
        return Err(Refusal::Unreadable);
    }
    // A `jmp rel32` here is an Arxan stub or another module's MinHook detour, which looks
    // byte-identical; chaining onto one is ordinary (`map_gfx` chains onto er-armament-icons' GFx
    // tag-parser detour every launch, and refusing it broke that on run br-20260916-193045-979a).
    // So this only reports; a caller that wants the body uses `detour_target_following_arxan`.
    if opening[0] == ARXAN_STUB_OPCODE {
        let _ = follow_arxan_stub(address);
    }
    let kind = classify_live(address)?;
    judge(kind, &opening, needed)?;
    Ok(kind)
}

/// The opcode Arxan leaves at a stubbed function entry: `jmp rel32`.
pub const ARXAN_STUB_OPCODE: u8 = 0xe9;
/// Length of that jump, and the number of bytes of the original prologue it displaces.
pub const ARXAN_STUB_LEN: usize = 5;

/// Where a detour on `entry` must actually be written.
///
/// Arxan rewrites the first five bytes of roughly a quarter of this game's function entries into a
/// `jmp rel32`, leaving bytes `5..` of the prologue in place. Measured 2026-09-16 on 1.17.1, 60
/// entries read from `/proc/<pid>/mem`: 43 byte-identical to the image, 17 opening with `0xe9`,
/// none differing any other way.
///
/// A detour written over the stub destroys Arxan's jump, and MinHook's trampoline becomes a copy of
/// it. A hook left at the entry catches nothing (`scripts/frida/force-canusegoods.js`:
/// `CanUseGoods` hooked at its entry logged zero calls).
///
/// `None` when the entry holds the image's own code: detour `entry` itself.
#[cfg(windows)]
pub fn follow_arxan_stub(entry: usize) -> Option<usize> {
    let mut opcode = [0u8; 1];
    if !unsafe { er_game_base::mem::read_bytes(entry, &mut opcode) } {
        return None;
    }
    if opcode[0] != ARXAN_STUB_OPCODE {
        return None;
    }
    let mut displacement = [0u8; 4];
    if !unsafe { er_game_base::mem::read_bytes(entry + 1, &mut displacement) } {
        hook_log(format_args!(
            "ARXAN STUB at 0x{entry:x} opens with 0x{ARXAN_STUB_OPCODE:02x} but its displacement              could not be read, so the body it jumps to is unknown"
        ));
        return None;
    }
    let relative = i32::from_le_bytes(displacement) as isize;
    let target = (entry + ARXAN_STUB_LEN).wrapping_add_signed(relative);
    let mut opening = [0u8; LANDING_OPENING_BYTES];
    let landing = match unsafe { er_game_base::mem::read_bytes(target, &mut opening) } {
        true => classify_landing(&opening),
        false => Landing::Other,
    };
    // Decimal: `{:+#x}` prints a negative `isize` as its two's complement, which reads as an
    // address.
    match landing {
        Landing::HookRelay { to } => hook_log(format_args!(
            "HOOKED ENTRY at 0x{entry:x}: jmp rel32 {relative} -> 0x{target:x}, a MinHook relay \
             (jmp [rip+0] -> 0x{to:x}) another module's detour left there, not an Arxan stub. The \
             detour chains on at the relay"
        )),
        Landing::Jump => hook_log(format_args!(
            "HOOKED ENTRY at 0x{entry:x}: jmp rel32 {relative} -> 0x{target:x}, which opens with \
             another jmp rel32: a hook relay a later detour has patched, not an Arxan stub. The \
             detour chains on at 0x{target:x}"
        )),
        Landing::Other => hook_log(format_args!(
            "ARXAN STUB at 0x{entry:x}: jmp rel32 {relative} -> 0x{target:x}. The detour belongs on the body, not the entry"
        )),
    }
    Some(target)
}

/// How many opening bytes of a jump's landing [`classify_landing`] reads: a whole MinHook relay.
const LANDING_OPENING_BYTES: usize = 14;
/// `jmp qword ptr [rip+0]`, the six bytes MinHook's x64 relay opens with; the absolute address it
/// jumps to follows them.
// Not a prologue: the opening of MinHook's own relay, compared against a jump's landing to tell a
// hook relay from an Arxan stub; no game function opens with it.
const HOOK_RELAY_OPCODE: [u8; 6] = [0xff, 0x25, 0x00, 0x00, 0x00, 0x00];

/// What the `jmp rel32` at a function entry lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Landing {
    /// MinHook's x64 relay: `jmp qword ptr [rip+0]` and the absolute address after it, which is
    /// the detour of whichever module wrote the jump at the entry.
    HookRelay { to: usize },
    /// Another `jmp rel32`: a relay whose first five bytes a later detour replaced, which is what
    /// stacking a second MinHook onto a relay leaves.
    Jump,
    /// Neither, which is the case an Arxan stub's body is expected to fall in.
    Other,
}

/// Classify a jump's landing from its opening bytes, so a log line tells a hook relay from an
/// Arxan stub. On 2026-10-22 every entry jump seen was a hook: the cursor predicate's entry jumped
/// to er-invasion-warp's relay at `0x13ff80fd3`, and `CanUseGoods`' to `0x13fff0453`, whose
/// MinHook slot at `0x13fff0440` held `CanUseGoods`' own `44 89 4c 24 20` and a jump back to entry
/// plus five.
pub(crate) fn classify_landing(opening: &[u8]) -> Landing {
    if opening.starts_with(&HOOK_RELAY_OPCODE) {
        let absolute = opening
            .get(HOOK_RELAY_OPCODE.len()..HOOK_RELAY_OPCODE.len() + 8)
            .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok());
        if let Some(absolute) = absolute {
            return Landing::HookRelay {
                to: u64::from_le_bytes(absolute) as usize,
            };
        }
    }
    if opening.first() == Some(&ARXAN_STUB_OPCODE) {
        return Landing::Jump;
    }
    Landing::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two functions with a gap between them, the shape every case below is cut from:
    /// `0x1000..0x1068` (the GFx tag-parse function's real extent), then padding, then
    /// `0x1080..0x1085`.
    const TABLE: [(u32, u32); 2] = [(0x1000, 0x1068), (0x1080, 0x1085)];

    fn lookup(index: usize) -> Option<(u32, u32)> {
        TABLE.get(index).copied()
    }

    fn classify_in_table(rva: u32) -> Option<EntryKind> {
        classify(rva, TABLE.len(), lookup)
    }

    /// A declared function start is an entry, and its extent comes back with it.
    #[test]
    fn a_declared_function_start_is_an_entry() {
        assert_eq!(
            classify_in_table(0x1000),
            Some(EntryKind::Entry { extent: 0x68 })
        );
        assert_eq!(
            classify_in_table(0x1080),
            Some(EntryKind::Entry { extent: 5 })
        );
    }

    /// Every byte inside a declared body is mid-function, including the one just past the entry.
    #[test]
    fn every_byte_inside_a_declared_body_is_mid_function() {
        for rva in [0x1001, 0x1030, 0x1067] {
            assert_eq!(
                classify_in_table(rva),
                Some(EntryKind::MidFunction {
                    begin: 0x1000,
                    end: 0x1068
                }),
                "rva 0x{rva:x} must not pass as a write site"
            );
        }
    }

    /// A gap between two functions is a leaf, and its room is the distance to the next entry --
    /// so the padding between them cannot be mistaken for unlimited space.
    #[test]
    fn a_gap_is_a_leaf_with_room_to_the_next_entry() {
        assert_eq!(
            classify_in_table(0x1068),
            Some(EntryKind::Leaf { room: 0x18 })
        );
        assert_eq!(classify_in_table(0x107e), Some(EntryKind::Leaf { room: 2 }));
    }

    /// Before the first record and after the last is a leaf too; the tail's room is unbounded, or
    /// every function at the end of `.text` would be refused.
    #[test]
    fn outside_the_table_is_a_leaf_at_both_ends() {
        assert_eq!(
            classify_in_table(0x400),
            Some(EntryKind::Leaf { room: 0xc00 })
        );
        assert_eq!(
            classify_in_table(0x2000),
            Some(EntryKind::Leaf { room: u32::MAX })
        );
    }

    /// An unreadable record refuses; treating it as "not found" would answer leaf for a
    /// mid-function address.
    #[test]
    fn an_unreadable_record_refuses_instead_of_answering() {
        assert_eq!(classify(0x1000, TABLE.len(), |_| None), None);
    }

    /// An empty or absurd table is not a table.
    #[test]
    fn an_implausible_table_is_refused() {
        assert_eq!(classify(0x1000, 0, lookup), None);
        assert_eq!(classify(0x1000, MAX_PLAUSIBLE_FUNCTIONS + 1, lookup), None);
    }

    /// The policy: mid-function is refused, an entry and a leaf are accepted.
    #[test]
    fn only_mid_function_is_refused_outright() {
        let code = [0x40, 0x53, 0x48, 0x83, 0xec, 0x40, 0x48, 0x8b];
        assert_eq!(
            judge(
                EntryKind::MidFunction {
                    begin: 0x1000,
                    end: 0x1068
                },
                &code,
                DETOUR_PATCH_BYTES
            ),
            Err(Refusal::MidFunction {
                begin: 0x1000,
                end: 0x1068
            })
        );
        assert_eq!(
            judge(EntryKind::Entry { extent: 0x68 }, &code, DETOUR_PATCH_BYTES),
            Ok(())
        );
        assert_eq!(
            judge(EntryKind::Leaf { room: 0x18 }, &code, DETOUR_PATCH_BYTES),
            Ok(())
        );
    }

    /// MinHook writes five bytes; a site with fewer than five to give is refused, entry or leaf.
    #[test]
    fn a_site_too_short_for_the_write_is_refused() {
        let code = [0x40, 0x53, 0x48, 0x83];
        assert_eq!(
            judge(EntryKind::Entry { extent: 4 }, &code, DETOUR_PATCH_BYTES),
            Err(Refusal::TooShort {
                room: 4,
                needed: DETOUR_PATCH_BYTES
            })
        );
        assert_eq!(
            judge(EntryKind::Leaf { room: 2 }, &code, DETOUR_PATCH_BYTES),
            Err(Refusal::TooShort {
                room: 2,
                needed: DETOUR_PATCH_BYTES
            })
        );
        // The same leaf is a fine place for a 2-byte write.
        assert_eq!(judge(EntryKind::Leaf { room: 2 }, &code, 2), Ok(()));
    }

    /// Alignment padding classifies as a leaf with room; only the opening bytes tell it apart.
    #[test]
    fn padding_is_refused_even_where_there_is_room_for_it() {
        assert_eq!(
            judge(
                EntryKind::Leaf { room: 0x18 },
                &[0xcc; 8],
                DETOUR_PATCH_BYTES
            ),
            Err(Refusal::Padding(INT3_PADDING))
        );
        assert_eq!(
            judge(
                EntryKind::Leaf { room: 0x18 },
                &[0x00; 8],
                DETOUR_PATCH_BYTES
            ),
            Err(Refusal::Padding(0))
        );
    }

    /// The relay the cursor predicate's entry jumped to on 2026-10-22 before a third detour patched
    /// it: `jmp [rip+0]` to er-invasion-warp's dispatcher at `0x6ffff81bada0`.
    #[test]
    fn a_minhook_relay_is_a_hook_not_an_arxan_stub() {
        let relay = [
            0xff, 0x25, 0x00, 0x00, 0x00, 0x00, 0xa0, 0xad, 0x1b, 0xf8, 0xff, 0x6f, 0x00, 0x00,
        ];
        assert_eq!(
            classify_landing(&relay),
            Landing::HookRelay {
                to: 0x6fff_f81b_ada0
            }
        );
    }

    /// The same relay after er-npc-summons stacked its own detour on it: five bytes of `jmp rel32`,
    /// then the tail of the original relay. Measured at `0x13ff80fd3`.
    #[test]
    fn a_relay_another_detour_patched_is_a_jump() {
        let patched = [
            0xe9, 0x6e, 0xfc, 0xfd, 0xff, 0x00, 0xa0, 0xad, 0x1b, 0xf8, 0xff, 0x6f, 0x00, 0x00,
        ];
        assert_eq!(classify_landing(&patched), Landing::Jump);
    }

    /// Code that is neither shape stays the Arxan case, and a relay cut short is not read past its
    /// end.
    #[test]
    fn other_code_and_a_short_read_are_neither() {
        let code = [0x48, 0x89, 0x5c, 0x24, 0x10, 0x48, 0x89, 0x6c, 0x24, 0x18];
        assert_eq!(classify_landing(&code), Landing::Other);
        assert_eq!(
            classify_landing(&[0xff, 0x25, 0x00, 0x00, 0x00, 0x00, 0xa0]),
            Landing::Other
        );
        assert_eq!(classify_landing(&[]), Landing::Other);
    }

    /// Every refusal says something different.
    #[test]
    fn each_refusal_describes_itself() {
        let described = [
            Refusal::Null,
            Refusal::OutsideText,
            Refusal::Unreadable,
            Refusal::Padding(INT3_PADDING),
            Refusal::MidFunction {
                begin: 0x1000,
                end: 0x1068,
            },
            Refusal::TooShort {
                room: 2,
                needed: DETOUR_PATCH_BYTES,
            },
            Refusal::NoFunctionTable,
        ]
        .map(Refusal::describe);
        for (index, text) in described.iter().enumerate() {
            assert!(!text.is_empty());
            assert!(
                !described[..index].contains(text),
                "two refusals share a description: {text}"
            );
        }
    }
}
