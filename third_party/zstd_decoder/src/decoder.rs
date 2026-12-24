// Copyright 2026 olivetty (https://github.com/olivetty)
// SPDX-License-Identifier: MIT

//! The decoder: what a frame keeps from block to block. Its methods are in the modules below, by concern.

use crate::bits::*;
use crate::checksum::xxh64;
use crate::exec::*;
use crate::fse::*;
use crate::tables::*;

mod frame;
mod huffman;
mod literals;
mod sequences;

pub(crate) use frame::decompress;

/// What a frame keeps from block to block, and the buffers reused by every block.
struct Decoder {
    // Huffman decoding table for literals: symbol | bits << 8, indexed by the next `huf_bits` bits. 0 bits: none yet.
    huf: [u16; 4096],
    huf_bits: u32,
    tables: [Fse; 3],
    have: [bool; 3],
    weights: Fse,
    reps: [u64; 3],
    lits: Vec<u8>,
    /// For each sequence table, a word per state: see `fill_dinfo`.
    dinfo: [[u64; 512]; 3],
}

impl Decoder {
    fn new() -> Decoder {
        Decoder {
            huf: [0u16; 4096],
            huf_bits: 0,
            tables: [Fse::new(), Fse::new(), Fse::new()],
            have: [false; 3],
            weights: Fse::new(),
            reps: [1, 4, 8],
            lits: Vec::new(),
            dinfo: [[0u64; 512]; 3],
        }
    }
}
