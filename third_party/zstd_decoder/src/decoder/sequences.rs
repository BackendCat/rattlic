// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT AND BSD-3-Clause
//
// `fill_dinfo` follows ZSTD_buildFSETable (its ZSTD_seqSymbol), and `run` follows ZSTD_decodeSequence and
// ZSTD_decompressSequences_body.
// This file follows libzstd v1.5.7 (BSD-3-Clause, Copyright (c) Meta Platforms, Inc. and affiliates), which was
// read for it: see LICENSE-LIBZSTD and the README's "Origin and licences".

//! The sequences section of a compressed block (RFC 8878, 3.1.1.3.2): the tables, and decoding and carrying out the
//! sequences.

use super::*;

impl Decoder {
    /// Folds into one word per state of table `kind` what a sequence needs from it, as libzstd's ZSTD_seqSymbol
    /// (lib/decompress/zstd_decompress_block.c, ZSTD_buildFSETable, v1.5.7): the base of the next state (bits 0 to
    /// 15), the bits to read for it (16 to 23), the extra bits of the code's value (24 to 31) and the value's base
    /// (32 to 63). One load per state then gives all of it. States are always below the table's size.
    fn fill_dinfo(&mut self, kind: usize) {
        let t = &self.tables[kind];
        let size = 1usize << (t.log & 15);
        let d = &mut self.dinfo[kind];
        let mut i = 0;
        while i < size && i < 512 {
            let code = t.sym[i] as usize;
            let (base, add) = if kind == LL {
                (LL_BASE[code & 63] as u64, LL_BITS[code & 63] as u64)
            } else if kind == ML {
                (ML_BASE[code & 63] as u64, ML_BITS[code & 63] as u64)
            } else {
                (1u64 << (code & 31), (code & 31) as u64)
            };
            d[i] = (base << 32) | (add << 24) | ((t.bits[i] as u64) << 16) | t.base[i] as u64;
            i += 1;
        }
    }

    /// Reads the FSE table for `kind` in `mode` from the front of `src`: the bytes used.
    fn sequence_table(&mut self, kind: usize, mode: u8, src: &[u8]) -> Result<usize, String> {
        if mode == 0 {
            let r = if kind == LL {
                self.tables[LL].build(&LL_DEFAULT, 6)
            } else if kind == OF {
                self.tables[OF].build(&OF_DEFAULT, 5)
            } else {
                self.tables[ML].build(&ML_DEFAULT, 6)
            };
            r?;
            self.fill_dinfo(kind);
            self.have[kind] = true;
            Ok(0)
        } else if mode == 1 {
            if src.is_empty() {
                return Err(bad("an RLE sequence table cut short"));
            }
            if src[0] as usize > MAX_CODE[kind] {
                return Err(bad("an RLE sequence code out of range"));
            }
            self.tables[kind].rle(src[0]);
            self.fill_dinfo(kind);
            self.have[kind] = true;
            Ok(1)
        } else if mode == 2 {
            let mut norm = [0i16; 64];
            let (count, log, used) = read_distribution(src, MAX_LOG[kind], MAX_CODE[kind], &mut norm)?;
            self.tables[kind].build(&norm[..count], log)?;
            self.fill_dinfo(kind);
            self.have[kind] = true;
            Ok(used)
        } else {
            if !self.have[kind] {
                return Err(bad("a repeated sequence table with none before it"));
            }
            Ok(0)
        }
    }

    /// Reads the header and tables of the sequences section (RFC 8878, 3.1.1.3.2): the number of sequences, and where
    /// their bitstream starts in `s`.
    pub(super) fn sequences(&mut self, s: &[u8], block_max: usize) -> Result<(usize, usize), String> {
        if s.is_empty() {
            return Err(bad("a sequences section cut short"));
        }
        let b0 = s[0] as usize;
        let mut p;
        let nseq;
        if b0 < 128 {
            nseq = b0;
            p = 1;
        } else if b0 < 255 {
            if s.len() < 2 {
                return Err(bad("a sequences header cut short"));
            }
            nseq = ((b0 - 128) << 8) + s[1] as usize;
            p = 2;
        } else {
            if s.len() < 3 {
                return Err(bad("a sequences header cut short"));
            }
            nseq = (s[1] as usize) + ((s[2] as usize) << 8) + 0x7F00;
            p = 3;
        }
        if nseq == 0 {
            if p != s.len() {
                return Err(bad("bytes after an empty sequences section"));
            }
            return Ok((0, p));
        }
        // Each match is at least 3 bytes long, and a block decodes to at most block_max.
        if nseq * 3 > block_max {
            return Err(bad("more sequences than a block can hold"));
        }
        if p >= s.len() {
            return Err(bad("a sequences header cut short"));
        }
        let modes = s[p];
        p += 1;
        if modes & 3 != 0 {
            return Err(bad("sequence modes with reserved bits set"));
        }
        p += self.sequence_table(LL, (modes >> 6) & 3, &s[p..])?;
        p += self.sequence_table(OF, (modes >> 4) & 3, &s[p..])?;
        p += self.sequence_table(ML, (modes >> 2) & 3, &s[p..])?;
        if p > s.len() {
            return Err(bad("sequence tables cut short"));
        }
        Ok((nseq, p))
    }

    /// Decodes the `nseq` sequences of the bitstream `src` and carries out each at once (`exec`), as libzstd's
    /// ZSTD_decompressSequences_body does (lib/decompress/zstd_decompress_block.c, v1.5.7): no list of sequences is
    /// kept. Literals come from `self.lits[..lit_len]`, output goes to `o` from `w0` on and stops before `end`.
    /// `floor` is where the frame starts in `o`. Returns where the output and the literals stand after the last one.
    pub(super) fn run(
        &self,
        src: &[u8],
        nseq: usize,
        o: &mut [u8],
        w0: usize,
        end: usize,
        lit_len: usize,
        floor: usize,
        window: u64,
        block_cap: bool,
        reps: &mut [u64; 3],
    ) -> Result<(usize, usize), String> {
        // Cut to what copies of 16 bytes may touch, so that the compiler can drop checks it then knows hold.
        let lits: &[u8] = &self.lits[..lit_len + 32];
        let o = &mut o[..end + 32];
        let mut r = Back::new(src)?;
        let lt = &self.tables[LL];
        let ot = &self.tables[OF];
        let mt = &self.tables[ML];
        let mut sl = r.read(lt.log) as usize & 511;
        let mut so = r.read(ot.log) as usize & 511;
        let mut sm = r.read(mt.log) as usize & 511;
        let mut rp = *reps;
        let mut w = w0;
        let mut lp = 0usize;
        let mut i = 0;
        // The fast part, as libzstd's ZSTD_decodeSequence (v1.5.7): one word per state (`fill_dinfo`), and the bits
        // in a word loaded 8 bytes at a time (lib/common/bitstream.h, BIT_DStream_t): `c` holds the stream's bits
        // from byte `ip` on, of which the top `used` are taken. It runs while 16 bytes or more lie below the word,
        // which is more than a sequence's 89 bits at most, so no sequence here reads before the stream's start, and
        // stops before the last sequence, which reads no states; the rest go through the loop below, one checked
        // read at a time.
        if r.pos >= 64 + 8 * 16 {
            let dl: &[u64; 512] = &self.dinfo[LL];
            let dof: &[u64; 512] = &self.dinfo[OF];
            let dm: &[u64; 512] = &self.dinfo[ML];
            let mut ip = (r.pos - 57) / 8;
            let mut used = (8 * ip + 64 - r.pos) as u32;
            let mut c = le64(src, ip);
            while i + 1 < nseq && ip >= 16 {
                let le = dl[sl];
                let oe = dof[so];
                let me = dm[sm];
                let ob = ((oe >> 24) & 31) as u32;
                let mb = ((me >> 24) & 31) as u32;
                let lb = ((le >> 24) & 31) as u32;
                let ov = (oe >> 32) + seq_bits(c, &mut used, ob);
                // A base under 2^17 plus at most 16 bits: no wrap.
                let mlv = ((me >> 32) as u32).wrapping_add(seq_bits(c, &mut used, mb) as u32);
                // At most 7 + 31 + 16 bits are taken by now; with the rest of the sequence's, more than 63 may be.
                if ob + mb + lb >= 31 {
                    seq_reload(&mut c, &mut ip, &mut used, src);
                }
                let llv = ((le >> 32) as u32).wrapping_add(seq_bits(c, &mut used, lb) as u32);
                sl = ((le & 0xffff) + seq_bits(c, &mut used, ((le >> 16) & 15) as u32)) as usize & 511;
                sm = ((me & 0xffff) + seq_bits(c, &mut used, ((me >> 16) & 15) as u32)) as usize & 511;
                so = ((oe & 0xffff) + seq_bits(c, &mut used, ((oe >> 16) & 15) as u32)) as usize & 511;
                seq_reload(&mut c, &mut ip, &mut used, src);
                let off = repeat_offset(ov, llv, &mut rp);
                w = exec(o, lits, w, lp, llv as usize, mlv as usize, off, end, lit_len, floor, window, block_cap)?;
                lp = lp.wrapping_add(llv as usize);
                i += 1;
            }
            r.pos = 8 * ip + 64 - used as usize;
        }
        while i < nseq {
            let oc = ot.sym[so] as u32 & 31;
            let lc = lt.sym[sl] as usize & 63;
            let mc = mt.sym[sm] as usize & 63;
            let ov = (1u64 << oc) + r.read(oc);
            let mlv = ML_BASE[mc] + r.read(ML_BITS[mc]) as u32;
            let llv = LL_BASE[lc] + r.read(LL_BITS[lc]) as u32;
            if i + 1 < nseq {
                sl = (lt.base[sl] as usize + r.read(lt.bits[sl] as u32) as usize) & 511;
                sm = (mt.base[sm] as usize + r.read(mt.bits[sm] as u32) as usize) & 511;
                so = (ot.base[so] as usize + r.read(ot.bits[so] as u32) as usize) & 511;
            }
            let off = repeat_offset(ov, llv, &mut rp);
            w = exec(o, lits, w, lp, llv as usize, mlv as usize, off, end, lit_len, floor, window, block_cap)?;
            lp += llv as usize;
            i += 1;
        }
        if r.over || r.pos != 0 {
            return Err(bad("a sequences bitstream that does not end exactly"));
        }
        *reps = rp;
        Ok((w, lp))
    }
}
