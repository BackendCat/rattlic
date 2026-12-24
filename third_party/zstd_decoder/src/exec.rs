// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT AND BSD-3-Clause
//
// `repeat_offset` follows ZSTD_decodeSequence, `exec` follows ZSTD_execSequence, ZSTD_wildcopy and ZSTD_overlapCopy8,
// and `seq_bits` and `seq_reload` follow BIT_readBitsFast and BIT_reloadDStream.
// This file follows libzstd v1.5.7 (BSD-3-Clause, Copyright (c) Meta Platforms, Inc. and affiliates), which was
// read for it: see LICENSE-LIBZSTD and the README's "Origin and licences".

//! The offset of a sequence and the copies that carry it out (RFC 8878, 3.1.1.4 and 3.1.2), and the bit helpers of
//! the fast sequences loop.

use crate::bits::{bad, le64};

/// The distance of a sequence whose offset value is `ov` and literals length `llv`, keeping the last three in `reps`
/// (RFC 8878, 3.1.2.5). A repeat offset of 0 is invalid: as in libzstd's ZSTD_decodeSequence (v1.5.7), it becomes a
/// distance too large for any match, which `exec` refuses.
#[inline(always)]
pub(crate) fn repeat_offset(ov: u64, llv: u32, reps: &mut [u64; 3]) -> u64 {
    if ov > 3 {
        let off = ov - 3;
        reps[2] = reps[1];
        reps[1] = reps[0];
        reps[0] = off;
        return off;
    }
    let idx = (ov - 1) as usize + if llv == 0 { 1 } else { 0 };
    if idx == 0 {
        return reps[0];
    }
    let mut off = if idx == 1 {
        reps[1]
    } else if idx == 2 {
        reps[2]
    } else {
        reps[0].wrapping_sub(1)
    };
    if off == 0 {
        off = u64::MAX;
    }
    if idx > 1 {
        reps[2] = reps[1];
    }
    reps[1] = reps[0];
    reps[0] = off;
    off
}

/// The error for a block whose output passes `block_max` (`block_cap`) or the output limit.
pub(crate) fn over_cap(block_cap: bool) -> String {
    if block_cap {
        bad("a block that decodes to more than its maximum size")
    } else {
        bad("output over the limit")
    }
}

/// Where the source of the second 4 bytes of a match of distance under 8 starts, from the first byte of its
/// source, and how far the source then moves for the 8-byte copies that follow: libzstd's ZSTD_overlapCopy8
/// (dec32table, and dec32table + 8 - dec64table).
const SPREAD_AT: [usize; 8] = [0, 1, 2, 1, 4, 4, 4, 4];
const SPREAD_NEXT: [usize; 8] = [0, 1, 2, 2, 4, 3, 2, 1];

/// Carries out one sequence (RFC 8878, 3.1.2.4): `ll` literals from `lits[lp..]`, then `ml` bytes from `off` bytes
/// back, written to `o` at `w`. Returns where the output then stands. Before writing it checks that the literals
/// are there, that the sequence ends before `end`, and that the match starts after `floor` and within `window`.
/// Copies are those of libzstd's ZSTD_execSequence (v1.5.7): 16 bytes at a time, so they may write up to 31 bytes
/// past the sequence, which the next one writes over or which `o` has room for past `end`; a match of distance under
/// 16 goes 8 bytes at a time, and one under 8 is first spread to a distance of 8 or more (ZSTD_overlapCopy8).
#[inline(always)]
pub(crate) fn exec(
    o: &mut [u8],
    lits: &[u8],
    w: usize,
    lp: usize,
    ll: usize,
    ml: usize,
    off: u64,
    end: usize,
    lit_len: usize,
    floor: usize,
    window: u64,
    block_cap: bool,
) -> Result<usize, String> {
    // The sums and differences below cannot wrap: the callers keep lp <= lit_len and floor <= w <= end, lengths
    // are under 2^18, and the slices are indexed with checks.
    if ll > lit_len.wrapping_sub(lp) {
        return Err(bad("sequences that use more literals than there are"));
    }
    if ll.wrapping_add(ml) > end.wrapping_sub(w) {
        return Err(over_cap(block_cap));
    }
    // Most sequences have 16 literals or fewer, and most matches are 16 bytes or shorter: one copy each.
    o[w..w.wrapping_add(16)].copy_from_slice(&lits[lp..lp.wrapping_add(16)]);
    if ll > 16 {
        let mut k = 16;
        while k < ll {
            o[w + k..w + k + 16].copy_from_slice(&lits[lp + k..lp + k + 16]);
            k += 16;
        }
    }
    let w = w.wrapping_add(ll);
    if off > w.wrapping_sub(floor) as u64 || off > window {
        if off == u64::MAX {
            return Err(bad("a repeat offset of 0"));
        }
        if off > w.wrapping_sub(floor) as u64 {
            return Err(bad("a match before the start of the frame"));
        }
        return Err(bad("a match over the window"));
    }
    let off = off as usize;
    let mut src = w.wrapping_sub(off);
    if off >= 16 {
        o.copy_within(src..src.wrapping_add(16), w);
        if ml > 16 {
            let mut k = 16;
            while k < ml {
                o.copy_within(src + k..src + k + 16, w + k);
                k += 16;
            }
        }
    } else {
        let mut d = w;
        if off < 8 {
            o[w] = o[src];
            o[w + 1] = o[src + 1];
            o[w + 2] = o[src + 2];
            o[w + 3] = o[src + 3];
            let s4 = src + SPREAD_AT[off & 7];
            o.copy_within(s4..s4 + 4, w + 4);
            src += SPREAD_NEXT[off & 7];
            d = w + 8;
        }
        while d < w + ml {
            o.copy_within(src..src + 8, d);
            src += 8;
            d += 8;
        }
    }
    Ok(w.wrapping_add(ml))
}

/// The next `n` bits (at most 31) of a sequences bitstream in `Decoder::sequences`' fast part, below the `used` bits
/// already taken from the top of `c` (libzstd's BIT_readBitsFast; 0 bits give 0).
#[inline(always)]
pub(crate) fn seq_bits(c: u64, used: &mut u32, n: u32) -> u64 {
    let v = ((c << (*used & 63)) >> 1) >> ((63 - (n & 31)) & 63);
    *used = used.wrapping_add(n & 31);
    v
}

/// Loads the word whose top bit is the next one to take (libzstd's BIT_reloadDStream, away from the stream's start).
#[inline(always)]
pub(crate) fn seq_reload(c: &mut u64, ip: &mut usize, used: &mut u32, src: &[u8]) {
    *ip = ip.wrapping_sub((*used >> 3) as usize);
    *used &= 7;
    *c = le64(src, *ip);
}
