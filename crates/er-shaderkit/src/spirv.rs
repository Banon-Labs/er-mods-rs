//! One SPIR-V instruction walker for every pass over a little-endian SPIR-V module in this
//! crate and in `er-objectkit`.
//!
//! A module is a 5-word header followed by instructions; each instruction's first word holds
//! its word count in the high half and its opcode in the low half. The walk starts after the
//! header and stops at the first instruction whose word count is `0` or runs past the end of
//! the module, so a truncated or corrupt tail ends the walk instead of indexing out of bounds.
//!
//! [`instructions`] borrows the module for read-only passes. A pass that rewrites words while
//! it walks uses [`Cursor`], which borrows the module only inside [`Cursor::next`], so the pass
//! may write between steps. The cursor reads each instruction's word count before handing it
//! out, so a rewrite of the current instruction never changes where the next one starts.

/// SPIR-V magic number, word 0 of every module.
pub const MAGIC: u32 = 0x0723_0203;
/// Words in the module header (magic, version, generator, bound, schema).
pub const HEADER_WORDS: usize = 5;

/// Word `i` of a little-endian SPIR-V byte stream.
pub fn word(spv: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([spv[i * 4], spv[i * 4 + 1], spv[i * 4 + 2], spv[i * 4 + 3]])
}

/// Overwrite word `i` of a little-endian SPIR-V byte stream.
pub fn write_word(spv: &mut [u8], i: usize, v: u32) {
    spv[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
}

/// True when `spv` is long enough for a header and starts with [`MAGIC`].
pub fn is_spirv(spv: &[u8]) -> bool {
    spv.len() >= HEADER_WORDS * 4 && word(spv, 0) == MAGIC
}

/// One instruction's position in the module, in words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    /// Word index of the instruction's first word (opcode + word count).
    pub index: usize,
    pub opcode: u16,
    /// Word count including the first word; always at least 1.
    pub word_count: usize,
}

impl Instruction {
    /// Word index of operand `k` (operand 0 is the word after the opcode word).
    pub fn operand_index(&self, k: usize) -> usize {
        self.index + 1 + k
    }

    /// The operand words of this instruction in a module already decoded to words.
    pub fn operands<'w>(&self, words: &'w [u32]) -> &'w [u32] {
        &words[self.index + 1..self.index + self.word_count]
    }
}

/// A position in a module's instruction stream that does not hold the module.
#[derive(Clone, Copy, Debug)]
pub struct Cursor {
    next: usize,
}

impl Default for Cursor {
    fn default() -> Self {
        Self::new()
    }
}

impl Cursor {
    /// A cursor at the first instruction after the header.
    pub fn new() -> Self {
        Self { next: HEADER_WORDS }
    }

    /// The instruction at the cursor, advancing past it; `None` at the end of the module or
    /// at an instruction whose word count is `0` or overruns the module.
    pub fn next(&mut self, spv: &[u8]) -> Option<Instruction> {
        let total = spv.len() / 4;
        let i = self.next;
        if i >= total {
            return None;
        }
        let word0 = word(spv, i);
        let word_count = (word0 >> 16) as usize;
        if word_count == 0 || i + word_count > total {
            self.next = total;
            return None;
        }
        self.next = i + word_count;
        Some(Instruction {
            index: i,
            opcode: (word0 & 0xffff) as u16,
            word_count,
        })
    }
}

/// Read-only iterator over a module's instructions (see [`Cursor`] for the stop rule).
pub struct Instructions<'a> {
    spv: &'a [u8],
    cursor: Cursor,
}

impl Iterator for Instructions<'_> {
    type Item = Instruction;

    fn next(&mut self) -> Option<Instruction> {
        self.cursor.next(self.spv)
    }
}

/// Iterate the instructions of `spv`, starting after the header. Does not check the magic;
/// callers check [`is_spirv`] first.
pub fn instructions(spv: &[u8]) -> Instructions<'_> {
    Instructions {
        spv,
        cursor: Cursor::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    const HEADER: [u32; 5] = [MAGIC, 0x0001_0600, 0, 20, 0];

    #[test]
    fn rejects_short_and_bad_magic() {
        assert!(!is_spirv(&[0u8; 8]));
        assert!(!is_spirv(&bytes(&[MAGIC, 0, 0, 0])));
        assert!(!is_spirv(&bytes(&[0xdead_beef, 0, 0, 0, 0])));
        assert!(is_spirv(&bytes(&HEADER)));
    }

    #[test]
    fn walks_each_instruction_once() {
        let mut w = HEADER.to_vec();
        w.extend([(2 << 16) | 17, 1]); // OpCapability Shader
        w.extend([(4 << 16) | 21, 2, 32, 0]); // OpTypeInt %2 32 0
        w.extend([(1 << 16) | 253]); // OpReturn
        let got: Vec<Instruction> = instructions(&bytes(&w)).collect();
        assert_eq!(
            got,
            vec![
                Instruction {
                    index: 5,
                    opcode: 17,
                    word_count: 2
                },
                Instruction {
                    index: 7,
                    opcode: 21,
                    word_count: 4
                },
                Instruction {
                    index: 11,
                    opcode: 253,
                    word_count: 1
                },
            ]
        );
        assert_eq!(got[1].operands(&w), &[2, 32, 0]);
        assert_eq!(got[1].operand_index(2), 10);
    }

    #[test]
    fn stops_at_zero_word_count_and_overrun() {
        let mut w = HEADER.to_vec();
        w.extend([(2 << 16) | 17, 1]);
        w.extend([0, 99]); // word count 0
        w.extend([(2 << 16) | 17, 1]); // never reached
        assert_eq!(instructions(&bytes(&w)).count(), 1);

        let mut w = HEADER.to_vec();
        w.extend([(2 << 16) | 17, 1]);
        w.extend([(9 << 16) | 71, 1, 2]); // claims 9 words, 3 remain
        assert_eq!(instructions(&bytes(&w)).count(), 1);

        // A trailing partial word is not a word.
        let mut b = bytes(&HEADER);
        b.extend([1, 2]);
        assert_eq!(instructions(&b).count(), 0);
    }

    #[test]
    fn cursor_allows_rewrites_between_steps() {
        let mut w = HEADER.to_vec();
        w.extend([(4 << 16) | 61, 2, 5, 10]); // OpLoad
        w.extend([(4 << 16) | 61, 2, 6, 10]); // OpLoad
        let mut b = bytes(&w);
        let mut cursor = Cursor::new();
        let mut seen = 0;
        while let Some(ins) = cursor.next(&b) {
            write_word(&mut b, ins.index, (4 << 16) | 83);
            write_word(&mut b, ins.operand_index(2), 3);
            seen += 1;
        }
        assert_eq!(seen, 2);
        assert_eq!(word(&b, 5), (4 << 16) | 83);
        assert_eq!(word(&b, 8), 3);
        assert_eq!(word(&b, 9), (4 << 16) | 83);
        assert_eq!(word(&b, 12), 3);
    }
}
