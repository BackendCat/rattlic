// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT

//! Frames and blocks (RFC 8878, 3.1.1): the headers, the raw, RLE and compressed blocks, and the checksum.

use super::*;

impl Decoder {
    /// Decodes the frame whose header starts at `start` (after the magic number), appending to `out`. Returns where
    /// the frame ends.
    fn frame(&mut self, input: &[u8], start: usize, out: &mut Vec<u8>, limit: usize) -> Result<usize, String> {
        let len = input.len();
        let mut pos = start;
        if pos >= len {
            return Err(bad("a frame header cut short"));
        }
        let descriptor = input[pos];
        pos += 1;
        let size_flag = descriptor >> 6;
        let single = (descriptor >> 5) & 1 == 1;
        if descriptor & 8 != 0 {
            return Err(bad("a frame header with its reserved bit set"));
        }
        let checksum = (descriptor >> 2) & 1 == 1;
        let dict_flag = descriptor & 3;
        let mut window: u64 = 0;
        if !single {
            if pos >= len {
                return Err(bad("a frame header cut short"));
            }
            let wd = input[pos];
            pos += 1;
            let base = 1u64 << (10 + (wd >> 3) as u32);
            window = base + (base / 8) * (wd & 7) as u64;
        }
        let dict_size = [0usize, 1, 2, 4][(dict_flag & 3) as usize];
        let size_size = if size_flag == 0 && single { 1 } else { [0usize, 2, 4, 8][(size_flag & 3) as usize] };
        if len - pos < dict_size + size_size {
            return Err(bad("a frame header cut short"));
        }
        if le_n(input, pos, dict_size) != 0 {
            return Err(bad("a frame that needs a dictionary"));
        }
        pos += dict_size;
        let mut content = le_n(input, pos, size_size);
        pos += size_size;
        if size_size == 2 {
            content += 256;
        }
        if single {
            window = content;
        }
        if window > MAX_WINDOW {
            return Err(bad("a window over 8 MiB"));
        }
        let room = limit - out.len();
        if size_size > 0 {
            if content > room as u64 {
                return Err(bad("output over the limit"));
            }
            if out.try_reserve(content as usize).is_err() {
                return Err(bad("no memory for the output"));
            }
        }
        let block_max = if window < MAX_BLOCK as u64 { window as usize } else { MAX_BLOCK };
        self.huf_bits = 0;
        self.have = [false; 3];
        self.reps = [1, 4, 8];
        let frame_start = out.len();
        loop {
            if len - pos < 3 {
                return Err(bad("a block header cut short"));
            }
            let header = (input[pos] as u32) | ((input[pos + 1] as u32) << 8) | ((input[pos + 2] as u32) << 16);
            pos += 3;
            let last = header & 1 == 1;
            let kind = (header >> 1) & 3;
            let size = (header >> 3) as usize;
            if size > block_max {
                return Err(bad("a block over its maximum size"));
            }
            if kind == 0 {
                if len - pos < size {
                    return Err(bad("a raw block cut short"));
                }
                if size > limit - out.len() {
                    return Err(bad("output over the limit"));
                }
                out.extend_from_slice(&input[pos..pos + size]);
                pos += size;
            } else if kind == 1 {
                if pos >= len {
                    return Err(bad("an RLE block cut short"));
                }
                if size > limit - out.len() {
                    return Err(bad("output over the limit"));
                }
                let byte = input[pos];
                pos += 1;
                let new_len = out.len() + size;
                out.resize(new_len, byte);
            } else if kind == 2 {
                if len - pos < size {
                    return Err(bad("a compressed block cut short"));
                }
                self.block(&input[pos..pos + size], out, frame_start, block_max, window, limit)?;
                pos += size;
            } else {
                return Err(bad("a block of the reserved type"));
            }
            if last {
                break;
            }
        }
        if size_size > 0 && (out.len() - frame_start) as u64 != content {
            return Err(bad("a frame whose size differs from its header"));
        }
        if checksum {
            if len - pos < 4 {
                return Err(bad("a checksum cut short"));
            }
            let want = le32(input, pos);
            pos += 4;
            if xxh64(&out[frame_start..]) as u32 != want {
                return Err(bad("a wrong checksum"));
            }
        }
        Ok(pos)
    }

    /// Decodes one compressed block (RFC 8878, 3.1.1.3) and appends what it gives to `out`.
    fn block(
        &mut self,
        b: &[u8],
        out: &mut Vec<u8>,
        frame_start: usize,
        block_max: usize,
        window: u64,
        limit: usize,
    ) -> Result<(), String> {
        // 32 bytes to spare, for literals copied 16 at a time.
        if self.lits.len() < MAX_BLOCK + 32 {
            self.lits.resize(MAX_BLOCK + 32, 0);
        }
        let (lit_len, used) = self.literals(b, block_max)?;
        let (nseq, p) = self.sequences(&b[used..], block_max)?;
        // Each sequence is checked against what the block may still write before it is carried out, as libzstd's
        // ZSTD_execSequence does, and copies move 16 bytes at a time: the output gets the room the block may use and
        // 32 bytes to spare, and is cut back to what was written.
        let w0 = out.len();
        let room = limit - w0;
        let block_cap = block_max <= room;
        let cap = if block_cap { block_max } else { room };
        out.resize(w0 + cap + 32, 0);
        let mut reps = self.reps;
        let (w, lp) = if nseq == 0 {
            (w0, 0)
        } else {
            self.run(&b[used + p..], nseq, &mut out[..], w0, w0 + cap, lit_len, frame_start, window, block_cap, &mut reps)?
        };
        self.reps = reps;
        let rest = lit_len - lp;
        if rest > w0 + cap - w {
            return Err(over_cap(block_cap));
        }
        out[w..w + rest].copy_from_slice(&self.lits[lp..lit_len]);
        out.truncate(w + rest);
        Ok(())
    }
}

/// Decodes `input`: one or more Zstandard frames and skippable frames, back to back. Fails on malformed input, on a
/// frame that needs a dictionary or a window over 8 MiB, and when the output would exceed `limit` bytes.
pub(crate) fn decompress(input: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    let mut decoder = Decoder::new();
    let mut pos = 0usize;
    while pos < input.len() {
        if input.len() - pos < 4 {
            return Err(bad("trailing bytes that are not a frame"));
        }
        let magic = le32(input, pos);
        if magic == FRAME_MAGIC {
            pos = decoder.frame(input, pos + 4, &mut out, limit)?;
        } else if magic & 0xFFFF_FFF0 == 0x184D_2A50 {
            if input.len() - pos < 8 {
                return Err(bad("a skippable frame cut short"));
            }
            let size = le32(input, pos + 4) as usize;
            if size > input.len() - pos - 8 {
                return Err(bad("a skippable frame cut short"));
            }
            pos += 8 + size;
        } else {
            return Err(bad("not a Zstandard frame"));
        }
    }
    Ok(out)
}
