//! Tier A: the PE header fields a DLL reads from a module mapped in this process.
//!
//! One locator finds a module's NT headers: the `MZ` signature at the base, `e_lfanew` at `+0x3c`
//! no larger than `0x1000`, and the `PE\0\0` signature where it points. Every reader here starts
//! from it, so a module whose headers are not a PE image answers `None` from every one of them.
//! Before this module the walk was written out nine times across six crates, with different caps,
//! some checking the signatures and some not, and one dereferencing raw pointers.
//!
//! Each reader returns the raw field. What a caller does when it is unreadable or zero (a fallback
//! extent, a refusal) stays with the caller, because the callers disagree on purpose.
//!
//! The walks are written against an injected reader, so the host tests run them over a synthetic
//! header buffer; the public functions pass the fault-safe [`crate::mem::read_bytes`].

/// `MZ`, little-endian: the first two bytes of every image.
const DOS_SIGNATURE: u16 = 0x5a4d;
/// `IMAGE_DOS_HEADER::e_lfanew`: offset of the NT headers from the base.
const DOS_LFANEW_OFFSET: usize = 0x3c;
/// Largest `e_lfanew` accepted. The headers of every image the linker writes sit in the first
/// page; a larger value is a misread base, not a PE image.
const LFANEW_MAX: u32 = 0x1000;
/// `PE\0\0`, little-endian.
const NT_SIGNATURE: u32 = 0x0000_4550;
/// `IMAGE_FILE_HEADER::NumberOfSections`, from the NT headers.
const FILE_NUMBER_OF_SECTIONS: usize = 6;
/// `IMAGE_FILE_HEADER::TimeDateStamp`, from the NT headers.
const FILE_TIMESTAMP: usize = 8;
/// `IMAGE_FILE_HEADER::SizeOfOptionalHeader`, from the NT headers.
const FILE_SIZE_OF_OPTIONAL_HEADER: usize = 20;
/// The optional header starts past the 4-byte signature and the 20-byte file header.
const OPTIONAL_HEADER: usize = 24;
/// `IMAGE_NT_OPTIONAL_HDR64_MAGIC`. Data directories move with the magic.
const OPTIONAL_MAGIC_PE32PLUS: u16 = 0x20b;
/// `AddressOfEntryPoint`, from the optional header (same in PE32 and PE32+).
const OPTIONAL_ENTRY_POINT: usize = 16;
/// `SizeOfImage`, from the optional header (same in PE32 and PE32+).
const OPTIONAL_SIZE_OF_IMAGE: usize = 0x38;
/// `DataDirectory[0]` in a PE32+ optional header.
const DATA_DIRECTORY_PE32PLUS: usize = 0x70;
/// `DataDirectory[0]` in a PE32 optional header.
const DATA_DIRECTORY_PE32: usize = 0x60;
/// Each data directory entry is `{ VirtualAddress: u32, Size: u32 }`.
const DATA_DIRECTORY_ENTRY_LEN: usize = 8;
/// `IMAGE_SECTION_HEADER` length.
const SECTION_HEADER_LEN: usize = 40;
/// Most section headers walked. 96 was the Windows loader's own limit for years; a count past it
/// is a misread header.
const MAX_SECTIONS: usize = 96;
/// The name [`text_section`] matches, NUL-padded to the 8-byte field.
const TEXT_SECTION_NAME: [u8; 8] = *b".text\0\0\0";

/// `IMAGE_SCN_MEM_WRITE`: the section is writable once mapped.
pub const SECTION_MEM_WRITE: u32 = 0x8000_0000;

/// The reader every walk is written against: fill `out` from `at`, or answer `false` when the whole
/// range is not readable.
type Read<'a> = &'a mut dyn FnMut(usize, &mut [u8]) -> bool;

/// One section header, as mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    /// The 8-byte name field, NUL-padded.
    pub name: [u8; 8],
    /// `VirtualSize`.
    pub virtual_size: u32,
    /// `VirtualAddress`, an rva from the image base.
    pub virtual_address: u32,
    /// `Characteristics` (`IMAGE_SCN_*` flags).
    pub characteristics: u32,
}

/// Three header fields that fingerprint a module without reading its code, so a hook on any of
/// its functions leaves them alone (er-invasion-warp's `ersc.dll` identity check).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderFields {
    /// `IMAGE_FILE_HEADER::TimeDateStamp`.
    pub timestamp: u32,
    /// `AddressOfEntryPoint`.
    pub entry_point: u32,
    /// `SizeOfImage`.
    pub size_of_image: u32,
}

/// The live reader: fault-safe, so a module whose headers are not mapped answers `None` instead of
/// faulting the calling thread.
fn live(at: usize, out: &mut [u8]) -> bool {
    // SAFETY: `read_bytes` has no precondition on the address; it goes through
    // `ReadProcessMemory`, which fails closed on unmapped memory.
    unsafe { crate::mem::read_bytes(at, out) }
}

fn u16_at(read: Read<'_>, at: usize) -> Option<u16> {
    let mut bytes = [0u8; 2];
    read(at, &mut bytes).then(|| u16::from_le_bytes(bytes))
}

fn u32_at(read: Read<'_>, at: usize) -> Option<u32> {
    let mut bytes = [0u8; 4];
    read(at, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

/// Address of the NT headers of the image at `base`. See the module docs for what is checked.
fn nt_headers_in(read: Read<'_>, base: usize) -> Option<usize> {
    if base == 0 || u16_at(read, base)? != DOS_SIGNATURE {
        return None;
    }
    let lfanew = u32_at(read, base.checked_add(DOS_LFANEW_OFFSET)?)?;
    if lfanew > LFANEW_MAX {
        return None;
    }
    let nt = base.checked_add(lfanew as usize)?;
    (u32_at(read, nt)? == NT_SIGNATURE).then_some(nt)
}

fn header_fields_in(read: Read<'_>, base: usize) -> Option<HeaderFields> {
    let nt = nt_headers_in(read, base)?;
    Some(HeaderFields {
        timestamp: u32_at(read, nt + FILE_TIMESTAMP)?,
        entry_point: u32_at(read, nt + OPTIONAL_HEADER + OPTIONAL_ENTRY_POINT)?,
        size_of_image: u32_at(read, nt + OPTIONAL_HEADER + OPTIONAL_SIZE_OF_IMAGE)?,
    })
}

fn size_of_image_in(read: Read<'_>, base: usize) -> Option<u32> {
    let nt = nt_headers_in(read, base)?;
    u32_at(read, nt + OPTIONAL_HEADER + OPTIONAL_SIZE_OF_IMAGE)
}

fn timestamp_in(read: Read<'_>, base: usize) -> Option<u32> {
    let nt = nt_headers_in(read, base)?;
    u32_at(read, nt + FILE_TIMESTAMP)
}

fn data_directory_in(read: Read<'_>, base: usize, index: usize) -> Option<(u32, u32)> {
    let nt = nt_headers_in(read, base)?;
    let optional = nt + OPTIONAL_HEADER;
    let directories = if u16_at(read, optional)? == OPTIONAL_MAGIC_PE32PLUS {
        optional + DATA_DIRECTORY_PE32PLUS
    } else {
        optional + DATA_DIRECTORY_PE32
    };
    let entry = directories + index * DATA_DIRECTORY_ENTRY_LEN;
    Some((u32_at(read, entry)?, u32_at(read, entry + 4)?))
}

/// `(address, count)` of the section header table, the count capped at [`MAX_SECTIONS`].
fn section_table_in(read: Read<'_>, base: usize) -> Option<(usize, usize)> {
    let nt = nt_headers_in(read, base)?;
    let count = u16_at(read, nt + FILE_NUMBER_OF_SECTIONS)? as usize;
    let optional_size = u16_at(read, nt + FILE_SIZE_OF_OPTIONAL_HEADER)? as usize;
    Some((
        nt + OPTIONAL_HEADER + optional_size,
        count.min(MAX_SECTIONS),
    ))
}

/// Section header `index` of the table at `table`.
fn section_in(read: Read<'_>, table: usize, index: usize) -> Option<Section> {
    let mut header = [0u8; SECTION_HEADER_LEN];
    if !read(table + index * SECTION_HEADER_LEN, &mut header) {
        return None;
    }
    let word = |at: usize| {
        u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };
    Some(Section {
        name: header[0..8].try_into().ok()?,
        virtual_size: word(8),
        virtual_address: word(12),
        characteristics: word(36),
    })
}

fn sections_in(read: Read<'_>, base: usize) -> Option<Vec<Section>> {
    let (table, count) = section_table_in(read, base)?;
    (0..count)
        .map(|index| section_in(read, table, index))
        .collect()
}

fn text_section_in(read: Read<'_>, base: usize) -> Option<(usize, usize)> {
    // One header at a time, stopping at the first match as both old walks did, so a header after
    // `.text` is never read.
    let (table, count) = section_table_in(read, base)?;
    let mut text = None;
    for index in 0..count {
        let section = section_in(read, table, index)?;
        if section.name == TEXT_SECTION_NAME {
            text = Some(section);
            break;
        }
    }
    let text = text?;
    if text.virtual_address == 0 || text.virtual_size == 0 {
        return None;
    }
    Some((
        base + text.virtual_address as usize,
        text.virtual_size as usize,
    ))
}

/// Address of the NT headers (`PE\0\0`) of the module mapped at `base`, or `None` if `base` is not
/// the start of a PE image.
#[must_use]
pub fn nt_headers(base: usize) -> Option<usize> {
    nt_headers_in(&mut live, base)
}

/// `SizeOfImage` of the module mapped at `base`, as the header holds it (zero included).
#[must_use]
pub fn size_of_image(base: usize) -> Option<u32> {
    size_of_image_in(&mut live, base)
}

/// `IMAGE_FILE_HEADER::TimeDateStamp` of the module mapped at `base`.
///
/// Not always a date: MSVC's `/Brepro` writes a content hash there.
#[must_use]
pub fn timestamp(base: usize) -> Option<u32> {
    timestamp_in(&mut live, base)
}

/// Timestamp, entry point and image size of the module at `base`, from one header walk.
#[must_use]
pub fn header_fields(base: usize) -> Option<HeaderFields> {
    header_fields_in(&mut live, base)
}

/// `(VirtualAddress, Size)` of data directory `index` (`IMAGE_DIRECTORY_ENTRY_*`) of the module at
/// `base`, raw: an absent directory reads as zeros.
#[must_use]
pub fn data_directory(base: usize, index: usize) -> Option<(u32, u32)> {
    data_directory_in(&mut live, base, index)
}

/// Every section header of the module at `base`, in table order (at most 96). `None` if any of
/// them is unreadable.
#[must_use]
pub fn sections(base: usize) -> Option<Vec<Section>> {
    sections_in(&mut live, base)
}

/// `(start_va, len)` of the first section named exactly `.text` in the module at `base`.
///
/// `None` when the headers are unreadable, no section has that name, or its address or size is
/// zero. The name must match all eight bytes: `.textbss` or `.text$mn` are not code to scan.
#[must_use]
pub fn text_section(base: usize) -> Option<(usize, usize)> {
    text_section_in(&mut live, base)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: usize = 0x1_4000_0000;
    const LFANEW: usize = 0x168;

    /// A synthetic mapped header page at [`BASE`]: `MZ`, `e_lfanew`, `PE\0\0`, a PE32+ optional
    /// header of `0xf0` bytes, and the given sections.
    struct Image {
        bytes: Vec<u8>,
    }

    impl Image {
        fn new(sections: &[(&[u8], u32, u32, u32)]) -> Self {
            let mut bytes = vec![0u8; 0x1000];
            bytes[0..2].copy_from_slice(b"MZ");
            bytes[0x3c..0x40].copy_from_slice(&(LFANEW as u32).to_le_bytes());
            let nt = LFANEW;
            bytes[nt..nt + 4].copy_from_slice(b"PE\0\0");
            bytes[nt + 6..nt + 8].copy_from_slice(&(sections.len() as u16).to_le_bytes());
            bytes[nt + 8..nt + 12].copy_from_slice(&0x6789_abcdu32.to_le_bytes());
            bytes[nt + 20..nt + 22].copy_from_slice(&0xf0u16.to_le_bytes());
            let optional = nt + 24;
            bytes[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
            bytes[optional + 16..optional + 20].copy_from_slice(&0x0123_4560u32.to_le_bytes());
            bytes[optional + 0x38..optional + 0x3c].copy_from_slice(&0x5dfd600u32.to_le_bytes());
            // DataDirectory[1] (imports) and [2] (resources).
            let dirs = optional + 0x70;
            bytes[dirs + 8..dirs + 12].copy_from_slice(&0x4c11000u32.to_le_bytes());
            bytes[dirs + 12..dirs + 16].copy_from_slice(&0x200u32.to_le_bytes());
            bytes[dirs + 16..dirs + 20].copy_from_slice(&0x4b21000u32.to_le_bytes());
            bytes[dirs + 20..dirs + 24].copy_from_slice(&0x35c00u32.to_le_bytes());
            let table = optional + 0xf0;
            for (index, (name, vsize, vaddr, flags)) in sections.iter().enumerate() {
                let at = table + index * 40;
                bytes[at..at + name.len()].copy_from_slice(name);
                bytes[at + 8..at + 12].copy_from_slice(&vsize.to_le_bytes());
                bytes[at + 12..at + 16].copy_from_slice(&vaddr.to_le_bytes());
                bytes[at + 36..at + 40].copy_from_slice(&flags.to_le_bytes());
            }
            Self { bytes }
        }

        /// The game's own table, measured from `eldenring.exe` 2.7.2.0's headers: two sections
        /// named `.text`, the first at rva 0x1000.
        fn game_like() -> Self {
            Self::new(&[
                (b".text", 0x29a_6400, 0x1000, 0x6000_0020),
                (b".interpr", 0xc000, 0x29a_8000, 0x6000_0020),
                (b".rdata", 0x116_3200, 0x29b_4000, 0x4000_0040),
                (b".data", 0xd5_1be4, 0x3b1_8000, 0xc000_0040),
                (b".text", 0x11e_7600, 0x4c1_6000, 0x6000_0020),
            ])
        }

        fn put(&mut self, at: usize, value: &[u8]) {
            self.bytes[at..at + value.len()].copy_from_slice(value);
        }

        fn reader(&self) -> impl FnMut(usize, &mut [u8]) -> bool + '_ {
            move |at, out| {
                let Some(start) = at.checked_sub(BASE) else {
                    return false;
                };
                let Some(chunk) = self.bytes.get(start..start + out.len()) else {
                    return false;
                };
                out.copy_from_slice(chunk);
                true
            }
        }
    }

    #[test]
    fn a_well_formed_image_answers_every_field() {
        let image = Image::game_like();
        let mut read = image.reader();
        assert_eq!(nt_headers_in(&mut read, BASE), Some(BASE + LFANEW));
        assert_eq!(size_of_image_in(&mut read, BASE), Some(0x5dfd600));
        assert_eq!(timestamp_in(&mut read, BASE), Some(0x6789_abcd));
        assert_eq!(
            header_fields_in(&mut read, BASE),
            Some(HeaderFields {
                timestamp: 0x6789_abcd,
                entry_point: 0x0123_4560,
                size_of_image: 0x5dfd600,
            })
        );
        assert_eq!(
            data_directory_in(&mut read, BASE, 1),
            Some((0x4c11000, 0x200))
        );
        assert_eq!(
            data_directory_in(&mut read, BASE, 2),
            Some((0x4b21000, 0x35c00))
        );
        assert_eq!(data_directory_in(&mut read, BASE, 12), Some((0, 0)));
        let sections = sections_in(&mut read, BASE).expect("readable table");
        assert_eq!(sections.len(), 5);
        assert_eq!(&sections[3].name, b".data\0\0\0");
        assert_eq!(
            sections[3].characteristics & SECTION_MEM_WRITE,
            SECTION_MEM_WRITE
        );
    }

    /// The copies this replaced split three ways on the signatures: crash-logging-core and
    /// er-net-effects checked both, `build_id::pe_timestamp` checked both, the game-base walks
    /// checked only `PE\0\0`, and the quickload, portrait and self-size walks checked neither.
    /// One locator now checks both for every caller.
    #[test]
    fn a_missing_signature_is_refused() {
        let mut image = Image::game_like();
        image.put(0, b"ZM");
        assert_eq!(size_of_image_in(&mut image.reader(), BASE), None);
        let mut image = Image::game_like();
        image.put(LFANEW, b"PX\0\0");
        assert_eq!(size_of_image_in(&mut image.reader(), BASE), None);
        assert_eq!(text_section_in(&mut image.reader(), BASE), None);
    }

    /// The cap crash-logging-core and er-net-effects used: an `e_lfanew` past the first page is a
    /// misread base. `0x1000` itself is accepted, as both of them did.
    #[test]
    fn an_lfanew_past_the_first_page_is_refused() {
        let mut image = Image::game_like();
        image.put(0x3c, &0x1001u32.to_le_bytes());
        assert_eq!(nt_headers_in(&mut image.reader(), BASE), None);
        let mut image = Image::game_like();
        image.bytes.resize(0x2000, 0);
        image.put(0x3c, &0x1000u32.to_le_bytes());
        image.put(0x1000, b"PE\0\0");
        assert_eq!(
            nt_headers_in(&mut image.reader(), BASE),
            Some(BASE + 0x1000)
        );
        // A negative `e_lfanew` read as i32 (er-net-effects' spelling) is a huge u32: refused.
        let mut image = Image::game_like();
        image.put(0x3c, &(-8i32).to_le_bytes());
        assert_eq!(nt_headers_in(&mut image.reader(), BASE), None);
    }

    #[test]
    fn an_unmapped_base_and_a_null_base_answer_none() {
        let image = Image::game_like();
        assert_eq!(size_of_image_in(&mut image.reader(), 0x7000_0000), None);
        let mut reads = 0usize;
        let mut counting = |_: usize, _: &mut [u8]| {
            reads += 1;
            true
        };
        assert_eq!(nt_headers_in(&mut counting, 0), None);
        assert_eq!(reads, 0, "a null base is refused before any read");
    }

    /// A zero `SizeOfImage` comes back as zero: whether that means "use a fallback" or "refuse"
    /// differs per caller and stays with the caller.
    #[test]
    fn a_zero_size_of_image_is_reported_not_replaced() {
        let mut image = Image::game_like();
        image.put(LFANEW + 24 + 0x38, &0u32.to_le_bytes());
        assert_eq!(size_of_image_in(&mut image.reader(), BASE), Some(0));
    }

    #[test]
    fn text_is_the_first_exact_text_section() {
        let image = Image::game_like();
        assert_eq!(
            text_section_in(&mut image.reader(), BASE),
            Some((BASE + 0x1000, 0x29a_6400))
        );
    }

    /// The choice between the two old matchers, pinned. er-quickload matched any name starting
    /// `.text`, so a `.textbss` before `.text` would have been taken as the code to scan and patch;
    /// er-game-base matched all eight bytes. The exact match is kept. On the game's own table
    /// (first section `.text`, see [`Image::game_like`]) the two agree.
    #[test]
    fn a_text_prefixed_section_is_not_text() {
        let image = Image::new(&[
            (b".textbss", 0x10_0000, 0x1000, 0xe000_00a0),
            (b".text", 0x2000, 0x10_1000, 0x6000_0020),
        ]);
        assert_eq!(
            text_section_in(&mut image.reader(), BASE),
            Some((BASE + 0x10_1000, 0x2000))
        );
        let image = Image::new(&[(b".text$mn", 0x2000, 0x1000, 0x6000_0020)]);
        assert_eq!(text_section_in(&mut image.reader(), BASE), None);
    }

    #[test]
    fn a_text_section_with_no_extent_is_refused() {
        let image = Image::new(&[(b".text", 0, 0x1000, 0x6000_0020)]);
        assert_eq!(text_section_in(&mut image.reader(), BASE), None);
        let image = Image::new(&[(b".text", 0x2000, 0, 0x6000_0020)]);
        assert_eq!(text_section_in(&mut image.reader(), BASE), None);
    }

    /// er-quickload's walk had no cap on the section count; er-game-base's capped it at 96. A
    /// count past 96 walks only the first 96, so a `.text` beyond them is not found.
    #[test]
    fn the_section_walk_stops_at_96() {
        let mut image = Image::new(&[(b".rdata", 0x10, 0x1000, 0)]);
        image.bytes.resize(0x2000, 0);
        image.put(LFANEW + 6, &200u16.to_le_bytes());
        let table = LFANEW + 24 + 0xf0;
        image.put(table + 96 * 40, b".text\0\0\0");
        image.put(table + 96 * 40 + 8, &0x10u32.to_le_bytes());
        image.put(table + 96 * 40 + 12, &0x2000u32.to_le_bytes());
        assert_eq!(text_section_in(&mut image.reader(), BASE), None);
        assert_eq!(
            sections_in(&mut image.reader(), BASE).map(|all| all.len()),
            Some(96)
        );
    }

    #[test]
    fn an_unreadable_section_header_fails_the_whole_table() {
        let mut image = Image::new(&[(b".rdata", 0x10, 0x1000, 0)]);
        // Claim more sections than the page holds.
        image.put(LFANEW + 6, &90u16.to_le_bytes());
        assert_eq!(sections_in(&mut image.reader(), BASE), None);
    }

    #[test]
    fn a_pe32_optional_header_moves_the_data_directories() {
        let mut image = Image::game_like();
        let optional = LFANEW + 24;
        image.put(optional, &0x10bu16.to_le_bytes());
        image.put(optional + 0x60 + 16, &0xabc000u32.to_le_bytes());
        image.put(optional + 0x60 + 20, &0x100u32.to_le_bytes());
        assert_eq!(
            data_directory_in(&mut image.reader(), BASE, 2),
            Some((0xabc000, 0x100))
        );
    }
}
