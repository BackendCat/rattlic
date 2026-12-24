# What is copied, and from where

## zstd_decoder

- Source: https://github.com/olivetty/zstd-decoder, commit 8f2b103fc3968b77199cc62e696eeea313507308.
- Copyright (c) 2026 olivetty, MIT licence: `zstd_decoder/LICENSE`. Four files follow the structure of libzstd and carry its
  BSD-3-Clause notice, Copyright (c) Meta Platforms, Inc. and affiliates: `zstd_decoder/LICENSE-LIBZSTD`.
- What it is for: restic compresses with Zstandard. Whatever the decoder gives for a blob is hashed afterwards, so a mistake
  in it shows as an error. The exception is a snapshot file, whose name covers only the compressed bytes.
- Checked before copying: every line was read, for effects and for loops or memory that a hostile file could drive.
  `tests/compare.py` holds it against libzstd, on whole and on damaged frames.

| File | From | SHA-256 |
|---|---|---|
| `zstd_decoder/LICENSE` | `LICENSE`, unchanged | 37a0003200c4faa4f8a75bec356462b9adca6d9215d96b8a14f5525a7e645d38 |
| `zstd_decoder/LICENSE-LIBZSTD` | `LICENSE-LIBZSTD`, unchanged | 7055266497633c9025b777c78eb7235af13922117480ed5c674677adc381c9d8 |
| `zstd_decoder/proofs/Invariants.antt` | `proofs/Invariants.antt`, extended | a7b85d11304b90aa20da4fe21a607856b246ad09ed85f11601b2eafa04f651a1 |
| `zstd_decoder/proofs/Lib.antt` | `proofs/Lib.antt`, extended | 3e79deadd0e8cc39a9f8d663790b3f89b09e71e14e9f9e1ce98ff1da465a43c6 |
| `zstd_decoder/src/bits.rt` | `src/bits.rs`, clauses added | 5157f0776d8418b222f57eeee4f1ee616e64668befc5faab4fd48e889014309f |
| `zstd_decoder/src/checksum.rs` | `src/checksum.rs`, unchanged | 5d920e82f896165b1c16931bf08932180ea4d4da65e36d61f7f8609fd6c4fd0a |
| `zstd_decoder/src/decoder.rt` | `src/decoder.rs`, clauses added | b02c21605409bcd59d1561cdffb4786bbe646cd489990a3086c7d9d8b49761e0 |
| `zstd_decoder/src/decoder/frame.rt` | `src/decoder/frame.rs`, clauses added | fa54209870ce0af58d618664aa54fe55a2a49c6ff5197fcb48ede694be8b8603 |
| `zstd_decoder/src/decoder/huffman.rt` | `src/decoder/huffman.rs`, clauses added | eaf053e03ec4c603b065b07d0f304f928fbd2e99cb3cb1f99c9d891b8753315b |
| `zstd_decoder/src/decoder/literals.rt` | `src/decoder/literals.rs`, clauses added | bb9652f205052840b7c8f60538b5ee6b796f6768caaadaca0b78d27d8a9aa6b2 |
| `zstd_decoder/src/decoder/sequences.rt` | `src/decoder/sequences.rs`, clauses added | d0958535b42b2a0295026e9fcbb912dc3f28cf437e678350212fd1f5b959a3b1 |
| `zstd_decoder/src/exec.rt` | `src/exec.rs`, clauses added | a64744311857a464ac7510bf5cd6c5f24a10ca753beb7f7675d45fd214b2400f |
| `zstd_decoder/src/fse.rt` | `src/fse.rs`, clauses added | c68f1e775176bd93b9b2d5b87c128a51bf5774daab4217a7f77dfd51b9484603 |
| `zstd_decoder/src/huf4.rt` | `src/huf4.rt`, clauses added | 24665dabad2d1cee04c508dc162ca93630d421a4168680397a91836b487b4f59 |
| `zstd_decoder/src/tables.rs` | `src/tables.rs`, unchanged | 0d4858658748635363ac1f1ea81ceaeb453cfa416d77beb6aea08b8fd6a31fc9 |

Where the list says "clauses added", we added contracts (`requires` and `ensures`), so that proofs can say more, and nothing else.
A `.rs` file with contracts has to be called `.rt`, and has a line `#![dialect(Rust)]`. The hash is that of the original.
`third_party/compare.py` takes our clauses out again and compares what is left with these hashes. "Extended" are the two files of
proofs, which Rattle's checker judges.

What is proved of the decoder: its arithmetic stays in range, and it does nothing but compute and use the heap. Not proved: that
no index is out of bounds, which would stop the program, that it ends, and that the bytes it gives are the right ones.

`zstd_decoder/src/lib.rt`, `zstd_decoder/specs/` and `zstd_decoder/BUILD.bazel` are ours. The original's root, tests and build script are not
copied, though some comments name them.

`../sealing/third_party/` has its own list.
