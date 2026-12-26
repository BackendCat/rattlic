//! One path for versions --read-data, saving a version, and the read-only stream.

use crate::error::{Error, hex};
use crate::folder::Packs;
use crate::progress::Delivery;
use repository::{Id, Index, Named, size_matches};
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
    let mut delivery = Delivery::new(pieces);
    loop {
        let size = delivery.bytes;
        let piece = match delivery.next(reader, index) {
            Ok(Some(piece)) => piece,
            Ok(None) => return check(size),
            Err(Some((id, fault))) => return Err(format!("piece {} at byte {size}: {}", hex(&id), Error::from(fault))),
            Err(None) => return Err("file size overflow".to_string()),
        };
        take(&piece).map_err(|e| format!("consumer at byte {size}: {e}"))?;
    }
}
