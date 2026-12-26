//! Making a repository.

use crate::error::{Error, hex};
use crate::folder::Repository;
use crate::maker::now;
use crate::open_folder::OpenFolder;
use crate::save::save;
use crate::seal::{random, seal};
use crate::texts::{self, Maker, Stretching};
use chunking::{Polynomial, chosen};
use cost::{ScryptParams, scrypt};
use repository::{Id, Keys};
use sha256::sha256;
use std::io;
use std::path::{Path, PathBuf};

const CONFIG: &str = "config";
const FOLDERS: [&str; 5] = ["data", "index", "keys", "locks", "snapshots"];
const FOLDER_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o400;

/// What scrypt costs whoever guesses passwords: 32 MiB, and about half a second.
const N: u64 = 1 << 15;
const R: u64 = 8;
const P: u64 = 11;

/// What a new disk of ext4 has. restic does not mind it either.
const LOST_AND_FOUND: &[u8] = b"lost+found";

impl Repository {
    /// Makes a repository in a folder that is empty or not there yet, and gives its id. If that fails, it removes what it made.
    pub fn create(folder: &Path, password: &[u8]) -> Result<String, Error> {
        let failed = |error| Error::File(folder.to_path_buf(), error);
        let above = OpenFolder::at(&folder_above(folder)).map_err(failed)?;
        let name = folder.file_name().map(Path::new);
        let is_new = match name.map(|name| above.make_folder(name, FOLDER_MODE)) {
            Some(Err(error)) if error.kind() != io::ErrorKind::AlreadyExists => return Err(failed(error)),
            Some(made) => made.is_ok(),
            None => false,
        };
        let mut made = Vec::new();
        let open = OpenFolder::at(folder).map_err(failed)?;
        let created = above.sync_names().map_err(failed).and_then(|()| {
            expect_empty(&open, folder)?;
            fill(&open, folder, password, &mut made)
        });
        // With a config it is a repository, and nothing is removed from one.
        if created.is_err() && matches!(open.has(Path::new(CONFIG)), Ok(false)) {
            // What can't be removed is no worse than before.
            for path in made.iter().rev() {
                let _ = open.remove_folder(path).or_else(|_| open.remove_file(path));
            }
            if let Some(name) = name.filter(|_| is_new) {
                let _ = above.remove_folder(name);
            }
        }
        created
    }
}

/// `made` gets what this makes, each path before those that lie in it. The config comes last, so what an interrupted call leaves is
/// no repository.
fn fill(open: &OpenFolder, folder: &Path, password: &[u8], made: &mut Vec<PathBuf>) -> Result<String, Error> {
    let failed = |error| Error::File(folder.to_path_buf(), error);
    let within_data = (0..=u8::MAX).map(|first| Path::new("data").join(hex(&[first])));
    for path in FOLDERS.iter().map(PathBuf::from).chain(within_data) {
        open.make_folder(&path, FOLDER_MODE).map_err(failed)?;
        made.push(path);
    }
    open.folder(Path::new("data")).and_then(|data| data.sync_names()).map_err(failed)?;

    let keys = Keys {
        encryption: random().map_err(Error::NoRandom)?,
        nonce: random().map_err(Error::NoRandom)?,
        r: random().map_err(Error::NoRandom)?,
    };
    let key_file = key_file(&keys, password)?;
    let key_name = hex(&sha256(&key_file));
    made.push(Path::new("keys").join(&key_name));
    let key_folder = open.folder(Path::new("keys")).map_err(failed)?;
    save(&key_folder, &key_name, &key_file, FILE_MODE).map_err(failed)?;

    let id: Id = random().map_err(Error::NoRandom)?;
    let config = seal(&keys, &texts::config(&id, polynomial()?.bits()))?;
    save(open, CONFIG, &config, FILE_MODE).map_err(failed)?;

    Repository::open(folder, password)?.polynomial()?;
    Ok(hex(&id))
}

fn expect_empty(open: &OpenFolder, path: &Path) -> Result<(), Error> {
    let names = open.names().map_err(|error| Error::File(path.to_path_buf(), error))?;
    if names.iter().any(|name| name == CONFIG.as_bytes()) {
        return Err(Error::IsRepository(path.to_path_buf()));
    }
    if names.iter().any(|name| name != LOST_AND_FOUND) { Err(Error::NotEmpty(path.to_path_buf())) } else { Ok(()) }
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
