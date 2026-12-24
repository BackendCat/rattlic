// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT

//! Little-endian reads and the backward bitstream of RFC 8878, 4.1.

pub(crate) fn bad(what: &str) -> String {
    String::from("zstd: ") + what
}

pub(crate) fn le32(d: &[u8], at: usize) -> u32 {
    (d[at] as u32) | ((d[at + 1] as u32) << 8) | ((d[at + 2] as u32) << 16) | ((d[at + 3] as u32) << 24)
}

pub(crate) fn le64(d: &[u8], at: usize) -> u64 {
    let s = &d[at..at + 8];
    u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
}

/// The little-endian number in `n` bytes at `at` (n <= 8), which the caller has checked are there.
pub(crate) fn le_n(d: &[u8], at: usize, n: usize) -> u64 {
    let mut v: u64 = 0;
    let mut k = 0;
    while k < n {
        v |= (d[at + k] as u64) << (8 * k);
        k += 1;
    }
    v
}

/// The index of the highest set bit of `v`, which is not 0.
pub(crate) fn high_bit(v: u32) -> u32 {
    31 - v.leading_zeros()
}

/// A bitstream read backwards, from its last byte down (RFC 8878, 4.1). `pos` is the number of bits left to read;
/// bits before the start read as zeros, and reading them sets `over`.
pub(crate) struct Back<'a> {
    pub(crate) d: &'a [u8],
    pub(crate) pos: usize,
    pub(crate) over: bool,
}

impl<'a> Back<'a> {
    pub(crate) fn new(d: &'a [u8]) -> Result<Back<'a>, String> {
        if d.is_empty() {
            return Err(bad("an empty bitstream"));
        }
        let last = d[d.len() - 1];
        if last == 0 {
            return Err(bad("a bitstream without its end mark"));
        }
        Ok(Back { d, pos: (d.len() - 1) * 8 + high_bit(last as u32) as usize, over: false })
    }

    /// Eight bytes from `at` as a little-endian word, with zeros past the end.
    #[inline]
    fn word(&self, at: usize) -> u64 {
        let len = self.d.len();
        if at + 8 <= len {
            return le64(self.d, at);
        }
        let mut v: u64 = 0;
        let mut k = 0;
        while at + k < len && k < 8 {
            v |= (self.d[at + k] as u64) << (8 * k);
            k += 1;
        }
        v
    }

    /// The next `n` bits (n <= 56) without consuming them; the first bit to be read is the highest.
    #[inline]
    pub(crate) fn peek(&self, n: u32) -> u64 {
        let n = n as usize;
        let mask = (1u64 << n) - 1;
        if self.pos >= n {
            let p = self.pos - n;
            (self.word(p >> 3) >> (p & 7)) & mask
        } else {
            (self.word(0) & ((1u64 << self.pos) - 1)) << (n - self.pos)
        }
    }

    #[inline]
    pub(crate) fn read(&mut self, n: u32) -> u64 {
        let v = self.peek(n);
        if (n as usize) <= self.pos {
            self.pos -= n as usize;
        } else {
            self.pos = 0;
            self.over = true;
        }
        v
    }
}
