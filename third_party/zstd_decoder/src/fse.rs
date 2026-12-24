// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT

//! Finite State Entropy tables (RFC 8878, 4.1.1): building them and reading their descriptions.

use crate::bits::{bad, high_bit};

/// An FSE decoding table (RFC 8878, 4.1.1): for each state, its symbol, how many bits to read for the next state, and
/// the base to add them to. Up to 2^9 states.
pub(crate) struct Fse {
    pub(crate) log: u32,
    pub(crate) sym: [u8; 512],
    pub(crate) bits: [u8; 512],
    pub(crate) base: [u16; 512],
}

impl Fse {
    pub(crate) fn new() -> Fse {
        Fse { log: 0, sym: [0u8; 512], bits: [0u8; 512], base: [0u16; 512] }
    }

    /// A table of one state that always gives `symbol` and reads no bits (RLE mode).
    pub(crate) fn rle(&mut self, symbol: u8) {
        self.log = 0;
        self.sym[0] = symbol;
        self.bits[0] = 0;
        self.base[0] = 0;
    }

    /// Builds the table from a normalized distribution whose absolute values (with -1 counting 1) sum to 2^log.
    pub(crate) fn build(&mut self, norm: &[i16], log: u32) -> Result<(), String> {
        if log > 9 || norm.len() > 256 {
            return Err(bad("an FSE table too large"));
        }
        let size = 1usize << log;
        let mut next = [0u32; 256];
        let mut high = size;
        let mut s = 0;
        while s < norm.len() {
            if norm[s] == -1 {
                if high == 0 {
                    return Err(bad("an FSE distribution that overflows its table"));
                }
                high -= 1;
                self.sym[high] = s as u8;
                next[s] = 1;
            }
            s += 1;
        }
        let step = (size >> 1) + (size >> 3) + 3;
        let mask = size - 1;
        let mut pos = 0usize;
        s = 0;
        while s < norm.len() {
            let count = norm[s];
            if count > 0 {
                next[s] = count as u32;
                let mut i = 0;
                while i < count {
                    self.sym[pos & 511] = s as u8;
                    // The step is odd, so the walk visits every position; at most `size` tries find one below `high`.
                    let mut tries = 0;
                    loop {
                        pos = (pos + step) & mask;
                        tries += 1;
                        if pos < high || tries > size {
                            break;
                        }
                    }
                    i += 1;
                }
            }
            s += 1;
        }
        if pos != 0 {
            return Err(bad("an FSE distribution that does not fill its table"));
        }
        let mut i = 0;
        while i < size {
            let symbol = self.sym[i] as usize;
            let state = next[symbol];
            if state == 0 {
                return Err(bad("an FSE table with a symbol of no probability"));
            }
            next[symbol] = state + 1;
            let top = high_bit(state);
            if top > log {
                return Err(bad("an FSE distribution that overflows its table"));
            }
            let nb = log - top;
            self.bits[i] = nb as u8;
            self.base[i] = ((state << nb) - size as u32) as u16;
            i += 1;
        }
        self.log = log;
        Ok(())
    }
}

/// Reads an FSE table description (RFC 8878, 4.1.1) from the front of `src` into `norm`: the number of symbols, the
/// accuracy log and the number of bytes used.
pub(crate) fn read_distribution(
    src: &[u8],
    max_log: u32,
    max_symbol: usize,
    norm: &mut [i16; 64],
) -> Result<(usize, u32, usize), String> {
    if src.is_empty() {
        return Err(bad("an FSE table description cut short"));
    }
    let log = (src[0] & 15) as u32 + 5;
    if log > max_log {
        return Err(bad("an FSE accuracy log too large"));
    }
    let mut bit = 4usize;
    let mut remaining: i32 = 1 << log;
    let mut count = 0usize;
    while remaining > 0 {
        if count > max_symbol || count >= 64 {
            return Err(bad("an FSE distribution with too many symbols"));
        }
        let bits = high_bit((remaining + 1) as u32) + 1;
        let v = forward_bits(src, bit, bits) as i32;
        let low_mask = (1i32 << (bits - 1)) - 1;
        let threshold = (1i32 << bits) - 1 - (remaining + 1);
        let value;
        if (v & low_mask) < threshold {
            value = v & low_mask;
            bit += bits as usize - 1;
        } else {
            value = if v > low_mask { v - threshold } else { v };
            bit += bits as usize;
        }
        let p = value - 1;
        norm[count] = p as i16;
        count += 1;
        remaining -= if p < 0 { 1 } else { p };
        if remaining < 0 {
            return Err(bad("an FSE distribution over its total"));
        }
        if p == 0 {
            loop {
                let repeat = forward_bits(src, bit, 2) as usize;
                bit += 2;
                let mut k = 0;
                while k < repeat {
                    if count > max_symbol || count >= 64 {
                        return Err(bad("an FSE distribution with too many symbols"));
                    }
                    norm[count] = 0;
                    count += 1;
                    k += 1;
                }
                if repeat != 3 {
                    break;
                }
            }
        }
        if bit > src.len() * 8 {
            return Err(bad("an FSE table description cut short"));
        }
    }
    Ok((count, log, (bit + 7) / 8))
}

/// `n` bits (n <= 16) of a little-endian bitstream read forwards from bit `at`, with zeros past the end.
fn forward_bits(src: &[u8], at: usize, n: u32) -> u32 {
    let byte = at >> 3;
    let mut w: u32 = 0;
    let mut k = 0;
    while k < 3 {
        if byte + k < src.len() {
            w |= (src[byte + k] as u32) << (8 * k);
        }
        k += 1;
    }
    (w >> (at & 7)) & ((1u32 << n) - 1)
}
