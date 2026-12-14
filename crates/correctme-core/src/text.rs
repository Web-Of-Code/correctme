//! Offset conversion between chars, UTF-16 code units and bytes.

use crate::Range;

/// Prefix tables for one text so any char offset converts in O(1).
pub struct Offsets {
    chars: Vec<char>,
    /// `utf16[i]` = UTF-16 offset of char `i`; has `len + 1` entries.
    utf16: Vec<usize>,
    /// `bytes[i]` = byte offset of char `i`; has `len + 1` entries.
    bytes: Vec<usize>,
}

impl Offsets {
    pub fn new(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let mut utf16 = Vec::with_capacity(chars.len() + 1);
        let mut bytes = Vec::with_capacity(chars.len() + 1);
        let (mut u, mut b) = (0, 0);
        for c in &chars {
            utf16.push(u);
            bytes.push(b);
            u += c.len_utf16();
            b += c.len_utf8();
        }
        utf16.push(u);
        bytes.push(b);
        Self { chars, utf16, bytes }
    }

    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    pub fn range(&self, start: usize, end: usize) -> Range {
        Range {
            chars: (start, end),
            utf16: (self.utf16[start], self.utf16[end]),
            bytes: (self.bytes[start], self.bytes[end]),
        }
    }

    /// Char offset for a UTF-16 offset (rounds down inside a surrogate pair).
    pub fn char_from_utf16(&self, u: usize) -> usize {
        match self.utf16.binary_search(&u) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }
}
