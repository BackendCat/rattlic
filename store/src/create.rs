//! Making a repository.

use crate::error::{Error, hex};
use crate::folder::Repository;
use crate::maker::now;
use crate::open_folder::OpenFolder;
use crate::save::save;
use crate::seal::{random, seal};
use crate::texts::{self, Maker, Stretching};
use chunking::{Polynomial, chosen};
use kdf::{ScryptParams, scrypt};
use repository::{Id, Keys};
use sha256::sha256;
use std::io;
use std::path::{Path, PathBuf};

const FOLDERS: [&str; 5] = ["data", "index", "keys", "locks", "snapshots"];
const FOLDER_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o400;

/// What scrypt costs whoever guesses passwords: 32 MiB, and about half a second.
const N: u64 = 1 << 15;
const R: u64 = 8;
const P: u64 = 11;

impl Repository {
    /// Makes a repository in a folder that is empty or not there yet, and gives its id. The config comes last, so what an
    /// interrupted call leaves is no repository.
    pub fn create(folder: &Path, password: &[u8]) -> Result<String, Error> {
        let failed = |error| Error::File(folder.to_path_buf(), error);
        let open = empty_folder(folder)?;
        for name in FOLDERS {
            open.make_folder(Path::new(name), FOLDER_MODE).map_err(failed)?;
        }
        let data = open.folder(Path::new("data")).map_err(failed)?;
        for first in 0..=u8::MAX {
            data.make_folder(Path::new(&hex(&[first])), FOLDER_MODE).map_err(failed)?;
        }
        data.sync_names().map_err(failed)?;

        let keys = Keys {
            encryption: random().map_err(Error::NoRandom)?,
            nonce: random().map_err(Error::NoRandom)?,
            r: random().map_err(Error::NoRandom)?,
        };
        let key_file = key_file(&keys, password)?;
        let key_folder = open.folder(Path::new("keys")).map_err(failed)?;
        save(&key_folder, &hex(&sha256(&key_file)), &key_file, FILE_MODE).map_err(failed)?;

        let id: Id = random().map_err(Error::NoRandom)?;
        let config = seal(&keys, &texts::config(&id, polynomial()?.bits()))?;
        save(&open, "config", &config, FILE_MODE).map_err(failed)?;

        Repository::open(folder, password)?.polynomial()?;
        Ok(hex(&id))
    }
}

fn empty_folder(path: &Path) -> Result<OpenFolder, Error> {
    let failed = |error| Error::File(path.to_path_buf(), error);
    let above = OpenFolder::at(&folder_above(path)).map_err(failed)?;
    if let Some(name) = path.file_name() {
        match above.make_folder(Path::new(name), FOLDER_MODE) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(failed(error)),
            _ => above.sync_names().map_err(failed)?,
        }
    }
    let folder = OpenFolder::at(path).map_err(failed)?;
    if folder.has(Path::new("config")).map_err(failed)? {
        return Err(Error::IsRepository(path.to_path_buf()));
    }
    if folder.names().map_err(failed)?.is_empty() { Ok(folder) } else { Err(Error::NotEmpty(path.to_path_buf())) }
}

fn folder_above(path: &Path) -> PathBuf {
    match path.parent() {
        Some(above) if !above.as_os_str().is_empty() => above.to_path_buf(),
        Some(_) => PathBuf::from("."),
        None => path.to_path_buf(),
    }
}

fn key_file(keys: &Keys, password: &[u8]) -> Result<Vec<u8>, Error> {
    let stretching = Stretching { n: N, r: R, p: P, salt: random().map_err(Error::NoRandom)? };
    let params = ScryptParams::new(N, R, P).expect("scrypt takes these numbers");
    let bytes = scrypt(password, &stretching.salt, params, 64);
    let mut own = Keys { encryption: [0; 32], nonce: [0; 16], r: [0; 16] };
    own.encryption.copy_from_slice(&bytes[..32]);
    own.nonce.copy_from_slice(&bytes[32..48]);
    own.r.copy_from_slice(&bytes[48..]);
    let maker = Maker::here().map_err(Error::NoMachine)?;
    Ok(texts::key_file(&now(), &maker, &stretching, &seal(&own, &texts::keys(keys))?))
}

fn polynomial() -> Result<Polynomial, Error> {
    loop {
        if let Some(polynomial) = chosen(u64::from_le_bytes(random().map_err(Error::NoRandom)?)) {
            return Ok(polynomial);
        }
    }
}
