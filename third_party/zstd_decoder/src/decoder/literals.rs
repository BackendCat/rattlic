// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT

//! The literals section of a compressed block (RFC 8878, 3.1.1.3.1).

use super::*;

impl Decoder {
    /// Decodes the literals section (RFC 8878, 3.1.1.3.1) into `self.lits`: how many literals, and how many bytes of
    /// the block it used.
    pub(super) fn literals(&mut self, b: &[u8], block_max: usize) -> Result<(usize, usize), String> {
        if b.is_empty() {
            return Err(bad("a literals section cut short"));
        }
        let h0 = b[0] as usize;
        let kind = h0 & 3;
        let format = (h0 >> 2) & 3;
        if kind < 2 {
            let (size, header) = if format == 0 || format == 2 {
                (h0 >> 3, 1usize)
            } else if format == 1 {
                if b.len() < 2 {
                    return Err(bad("a literals header cut short"));
                }
                ((h0 >> 4) + ((b[1] as usize) << 4), 2usize)
            } else {
                if b.len() < 3 {
                    return Err(bad("a literals header cut short"));
                }
                ((h0 >> 4) + ((b[1] as usize) << 4) + ((b[2] as usize) << 12), 3usize)
            };
            if size > block_max {
                return Err(bad("literals over the block's maximum size"));
            }
            if kind == 0 {
                if b.len() - header < size {
                    return Err(bad("raw literals cut short"));
                }
                self.lits[..size].copy_from_slice(&b[header..header + size]);
                return Ok((size, header + size));
            }
            if b.len() <= header {
                return Err(bad("RLE literals cut short"));
            }
            let byte = b[header];
            let mut k = 0;
            while k < size {
                self.lits[k] = byte;
                k += 1;
            }
            return Ok((size, header + 1));
        }
        let (header, bits) = if format < 2 {
            (3usize, 10u32)
        } else if format == 2 {
            (4usize, 14u32)
        } else {
            (5usize, 18u32)
        };
        let four = format != 0;
        if b.len() < header {
            return Err(bad("a literals header cut short"));
        }
        let h = le_n(b, 0, header);
        let mask = (1u64 << bits) - 1;
        let size = ((h >> 4) & mask) as usize;
        let csize = ((h >> (4 + bits)) & mask) as usize;
        if size > block_max {
            return Err(bad("literals over the block's maximum size"));
        }
        if b.len() - header < csize {
            return Err(bad("compressed literals cut short"));
        }
        let c = &b[header..header + csize];
        let mut p = 0usize;
        if kind == 2 {
            p = self.huffman_table(c)?;
        } else if self.huf_bits == 0 {
            return Err(bad("treeless literals with no Huffman table before them"));
        }
        let streams = &c[p..];
        if !four {
            self.huffman_stream(streams, 0, size)?;
        } else {
            if size < 6 {
                return Err(bad("4-stream literals with fewer than 6 bytes"));
            }
            if streams.len() < 10 {
                return Err(bad("a literals jump table cut short"));
            }
            let s1 = (streams[0] as usize) | ((streams[1] as usize) << 8);
            let s2 = (streams[2] as usize) | ((streams[3] as usize) << 8);
            let s3 = (streams[4] as usize) | ((streams[5] as usize) << 8);
            if s1 + s2 + s3 + 6 >= streams.len() {
                return Err(bad("a literals jump table past its streams"));
            }
            let seg = (size + 3) / 4;
            let a = 6;
            let bb = a + s1;
            let cc = bb + s2;
            let dd = cc + s3;
            let _ = seg;
            self.huffman4(streams, [a, bb, cc, dd, streams.len()], size)?;
        }
        Ok((size, header + csize))
    }
}
