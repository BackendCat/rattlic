//! Encrypting, and the random bytes for it.

use crate::error::Error;
use rattlic_aes::{aes128_block, aes256_ctr};
use rattlic_poly1305::poly1305;
use repository::{Keys, unseal};
use std::io;
use std::os::linux;

/// So many bytes come before and behind what is encrypted.
pub(crate) const NONCE_BYTES: usize = 16;
pub(crate) const TAG_BYTES: usize = 16;

/// The nonce, the encrypted text and the tag. It is opened again at once, so that no mistake here or in the machine's memory
/// gets into a repository unseen.
pub(crate) fn seal(keys: &Keys, plain: &[u8]) -> Result<Vec<u8>, Error> {
    let nonce: [u8; NONCE_BYTES] = random().map_err(Error::NoRandom)?;
    let encrypted = aes256_ctr(&keys.encryption, &nonce, plain);
    let mut one_time_key = [0; 32];
    one_time_key[..16].copy_from_slice(&keys.r);
    one_time_key[16..].copy_from_slice(&aes128_block(&keys.nonce, &nonce));
    let tag = poly1305(&one_time_key, &encrypted);

    let mut sealed = Vec::with_capacity(NONCE_BYTES + encrypted.len() + TAG_BYTES);
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&encrypted);
    sealed.extend_from_slice(&tag);
    if unseal(keys, &sealed).as_deref() == Some(plain) { Ok(sealed) } else { Err(Error::Unreadable("what was encrypted")) }
}

pub(crate) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    if N == 0 {
        return Ok(bytes);
    }
    let count = linux::getrandom(&mut bytes, 0);
    if count == N as isize {
        return Ok(bytes);
    }
    crate::open_folder::done(count)?;
    Err(io::Error::other("the system gave too few random bytes"))
}
