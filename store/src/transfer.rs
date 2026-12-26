//! One path for versions --read-data, saving a version, and the read-only stream.

use crate::error::{Error, hex};
use crate::folder::Packs;
use repository::{Id, Index, Kind, Named, open_blob, size_matches};
use std::io;

pub(crate) fn check_size(expected: Option<u64>, size: u64) -> Result<u64, String> {
    if !size_matches(expected, size) {
        return Err(format!("snapshot says {} bytes, pieces give {size}", expected.unwrap()));
    }
    Ok(size)
}

/// Deliver one authenticated piece at a time. Only the final Ok commits the stream.
pub(crate) fn transfer(
    reader: &mut Packs,
    index: &Index,
    pieces: &[Id],
    check: impl FnOnce(u64) -> Result<u64, String>,
    mut take: impl FnMut(&Named) -> io::Result<()>,
) -> Result<u64, String> {
    let mut size = 0u64;
    for id in pieces {
        let piece = open_blob(reader, index, Kind::Data, id)
            .map_err(|e| format!("piece {} at byte {size}: {}", hex(id), Error::from(e)))?;
        let end = size.checked_add(piece.bytes().len() as u64).ok_or("file size overflow")?;
        take(&piece).map_err(|e| format!("consumer at byte {size}: {e}"))?;
        size = end;
    }
    check(size)
}
