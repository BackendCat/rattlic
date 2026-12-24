// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT AND BSD-3-Clause
//
// `huffman4` calls the loop of huf4.rt, which follows HUF_decompress4X1_usingDTable_internal_fast_c_loop.
// This file follows libzstd v1.5.7 (BSD-3-Clause, Copyright (c) Meta Platforms, Inc. and affiliates), which was
// read for it: see LICENSE-LIBZSTD and the README's "Origin and licences".

//! The Huffman literals of a block (RFC 8878, 4.2): the tree, its FSE-coded weights, and the one and four streams.

use super::*;

/// Decodes literals into `dst[from..]` one at a time from `r`, with the Huffman table `huf` of `hb` bits; the stream
/// must then be used up exactly.
fn huffman_tail(huf: &[u16; 4096], hb: u32, mut r: Back, dst: &mut [u8], from: usize) -> Result<(), String> {
    let mut i = from;
    while i < dst.len() {
        let e = huf[(r.peek(hb) as usize) & 4095];
        let nb = (e >> 8) as usize;
        if nb > r.pos {
            return Err(bad("a Huffman stream read past its start"));
        }
        r.pos -= nb;
        dst[i] = e as u8;
        i += 1;
    }
    if r.pos != 0 {
        return Err(bad("a Huffman stream with bits left over"));
    }
    Ok(())
}

impl Decoder {
    /// Reads a Huffman tree description (RFC 8878, 4.2.1) and builds the literals table. Returns the bytes used.
    pub(super) fn huffman_table(&mut self, c: &[u8]) -> Result<usize, String> {
        if c.is_empty() {
            return Err(bad("a Huffman tree description cut short"));
        }
        let hb = c[0] as usize;
        let mut weights = [0u8; 256];
        let n;
        let used;
        if hb >= 128 {
            n = hb - 127;
            let bytes = (n + 1) / 2;
            if c.len() - 1 < bytes {
                return Err(bad("Huffman weights cut short"));
            }
            let mut i = 0;
            while i < n {
                let byte = c[1 + i / 2];
                weights[i] = if i % 2 == 0 { byte >> 4 } else { byte & 15 };
                i += 1;
            }
            used = 1 + bytes;
        } else {
            if c.len() - 1 < hb {
                return Err(bad("Huffman weights cut short"));
            }
            n = self.fse_weights(&c[1..1 + hb], &mut weights)?;
            used = 1 + hb;
        }
        // The last symbol's weight completes the sum of 2^(weight-1) to a power of two (RFC 8878, 4.2.1.1).
        let mut rank = [0u32; 16];
        let mut sum: u32 = 0;
        let mut i = 0;
        while i < n {
            let wt = weights[i] as u32;
            if wt > HUF_MAX_BITS {
                return Err(bad("a Huffman weight too large"));
            }
            if wt > 0 {
                sum += 1 << (wt - 1);
            }
            rank[wt as usize] += 1;
            i += 1;
        }
        if sum == 0 {
            return Err(bad("a Huffman tree with no weights"));
        }
        let max_bits = high_bit(sum) + 1;
        if max_bits > HUF_MAX_BITS {
            return Err(bad("a Huffman tree too deep"));
        }
        let left = (1u32 << max_bits) - sum;
        if left & (left - 1) != 0 {
            return Err(bad("Huffman weights that do not complete to a power of two"));
        }
        let last = high_bit(left) + 1;
        weights[n] = last as u8;
        rank[last as usize] += 1;
        if rank[1] < 2 || rank[1] & 1 != 0 {
            return Err(bad("a Huffman tree with a wrong number of longest codes"));
        }
        // Codes go to symbols by increasing weight, then increasing symbol; a symbol of weight w fills 2^(w-1) slots.
        let mut start = [0u32; 16];
        let mut acc = 0u32;
        let mut wt = 1;
        while wt <= HUF_MAX_BITS as usize {
            start[wt] = acc;
            acc += rank[wt] << (wt - 1);
            wt += 1;
        }
        let mut s = 0;
        while s <= n {
            let w = weights[s] as usize;
            if w > 0 {
                let count = 1u32 << (w - 1);
                let entry = (s as u16) | (((max_bits + 1 - w as u32) as u16) << 8);
                let first = start[w];
                let mut k = 0;
                while k < count {
                    self.huf[((first + k) & 4095) as usize] = entry;
                    k += 1;
                }
                start[w] = first + count;
            }
            s += 1;
        }
        self.huf_bits = max_bits;
        Ok(used)
    }

    /// Decodes FSE-compressed Huffman weights (RFC 8878, 4.2.1.2) into `weights`: how many there are.
    fn fse_weights(&mut self, src: &[u8], weights: &mut [u8; 256]) -> Result<usize, String> {
        let mut norm = [0i16; 64];
        let (count, log, used) = read_distribution(src, 6, HUF_MAX_BITS as usize, &mut norm)?;
        self.weights.build(&norm[..count], log)?;
        let t = &self.weights;
        let mut r = Back::new(&src[used..])?;
        let mut s1 = r.read(log) as usize & 511;
        let mut s2 = r.read(log) as usize & 511;
        if r.over {
            return Err(bad("FSE-coded Huffman weights cut short"));
        }
        // At most 255 weights: the 256th symbol's weight is implied. Each write is checked against that.
        let mut n = 0usize;
        loop {
            if n >= 254 {
                return Err(bad("too many Huffman weights"));
            }
            weights[n] = t.sym[s1];
            n += 1;
            s1 = (t.base[s1] as usize + r.read(t.bits[s1] as u32) as usize) & 511;
            if r.over {
                weights[n] = t.sym[s2];
                n += 1;
                break;
            }
            weights[n] = t.sym[s2];
            n += 1;
            s2 = (t.base[s2] as usize + r.read(t.bits[s2] as u32) as usize) & 511;
            if r.over {
                if n >= 255 {
                    return Err(bad("too many Huffman weights"));
                }
                weights[n] = t.sym[s1];
                n += 1;
                break;
            }
        }
        Ok(n)
    }

    /// Decodes `count` literals from one Huffman-coded stream into `self.lits[at..]`; the stream must end exactly.
    pub(super) fn huffman_stream(&mut self, src: &[u8], at: usize, count: usize) -> Result<(), String> {
        let r = Back::new(src)?;
        if at + count > self.lits.len() {
            return Err(bad("literals over their buffer"));
        }
        huffman_tail(&self.huf, self.huf_bits, r, &mut self.lits[at..at + count], 0)
    }

    /// Decodes the four streams of `size` literals, stream `k` being `src[at[k]..at[k + 1]]`, into `self.lits`. Most
    /// symbols are decoded by libzstd's fast loop (lib/decompress/huf_decompress.c,
    /// HUF_decompress4X1_usingDTable_internal_fast_c_loop, v1.5.7): the four streams side by side, so that their
    /// lookups overlap, and five symbols from each between loads. A stream's bits are then held from the top of a
    /// word down, above a 1 that marks how many were taken since the word was loaded. That loop is `huf4::fast4`,
    /// in plain Rattle, whose indices are proved in range when the crate is built. It runs only while every stream
    /// has 8 bytes or more before what it holds, so that its symbols never take bits from before its start; each
    /// stream's last symbols are decoded one at a time, as `huffman_stream` does, which checks its end.
    pub(super) fn huffman4(&mut self, src: &[u8], at: [usize; 5], size: usize) -> Result<(), String> {
        let seg = (size + 3) / 4;
        if size > self.lits.len() || 3 * seg > size {
            return Err(bad("literals over their buffer"));
        }
        let hb = self.huf_bits;
        let huf: &[u16; 4096] = &self.huf;
        let (d0, rest) = self.lits[..size].split_at_mut(seg);
        let (d1, rest) = rest.split_at_mut(seg);
        let (d2, d3) = rest.split_at_mut(seg);
        let mut i = 0;
        while i < 4 {
            if at[i] >= at[i + 1] {
                return Err(bad("an empty bitstream"));
            }
            if src[at[i + 1] - 1] == 0 {
                return Err(bad("a Huffman stream without its end mark"));
            }
            i += 1;
        }
        let mut o = [0usize; 4];
        let mut pos = [0usize; 4];
        if at[1] - at[0] >= 8 && at[2] - at[1] >= 8 && at[3] - at[2] >= 8 && at[4] - at[3] >= 8 {
            let shift = (64 - hb) & 63;
            let p0 = at[1] - 8;
            let p1 = at[2] - 8;
            let p2 = at[3] - 8;
            let p3 = at[4] - 8;
            let b0 = (le64(src, p0) | 1) << ((8 - high_bit(src[at[1] - 1] as u32)) & 63);
            let b1 = (le64(src, p1) | 1) << ((8 - high_bit(src[at[2] - 1] as u32)) & 63);
            let b2 = (le64(src, p2) | 1) << ((8 - high_bit(src[at[3] - 1] as u32)) & 63);
            let b3 = (le64(src, p3) | 1) << ((8 - high_bit(src[at[4] - 1] as u32)) & 63);
            let f = crate::huf4::fast4(
                huf,
                shift,
                src,
                [at[0] + 8, at[1] + 8, at[2] + 8, at[3] + 8],
                crate::huf4::Four { p0, p1, p2, p3, b0, b1, b2, b3, o0: 0, o1: 0, o2: 0, o3: 0 },
                d0,
                d1,
                d2,
                d3,
            );
            // The bits left in each stream: those before the word, and those of the word below its top.
            pos = [
                (f.p0 - at[0]) * 8 + 64 - f.b0.trailing_zeros() as usize,
                (f.p1 - at[1]) * 8 + 64 - f.b1.trailing_zeros() as usize,
                (f.p2 - at[2]) * 8 + 64 - f.b2.trailing_zeros() as usize,
                (f.p3 - at[3]) * 8 + 64 - f.b3.trailing_zeros() as usize,
            ];
            o = [f.o0, f.o1, f.o2, f.o3];
        } else {
            i = 0;
            while i < 4 {
                pos[i] = Back::new(&src[at[i]..at[i + 1]])?.pos;
                i += 1;
            }
        }
        huffman_tail(huf, hb, Back { d: &src[at[0]..at[1]], pos: pos[0], over: false }, d0, o[0])?;
        huffman_tail(huf, hb, Back { d: &src[at[1]..at[2]], pos: pos[1], over: false }, d1, o[1])?;
        huffman_tail(huf, hb, Back { d: &src[at[2]..at[3]], pos: pos[2], over: false }, d2, o[2])?;
        huffman_tail(huf, hb, Back { d: &src[at[3]..at[4]], pos: pos[3], over: false }, d3, o[3])
    }
}
