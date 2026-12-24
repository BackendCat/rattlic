//! The repository's folder: opening it, and reading its files and blobs.

use crate::error::{Error, hex};
use encoding::from_hex;
use repository::{
    Blob, Damage, Id, Index, KeyError, Keys, Kind, Node, Pack, Piece, Snapshot, is_known_version, is_named, open_header,
    open_key_file, read_index, read_snapshot, read_tree,
};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use unpacking::{open_blob, open_file};

/// The size of the number at a pack's end, which says how long its header is.
const TAIL: u64 = 4;

pub struct Repository {
    pub(crate) folder: PathBuf,
    keys: Keys,
}

/// A snapshot and the name of its file.
pub struct Found {
    pub id: String,
    pub snapshot: Snapshot,
}

impl Repository {
    /// Tries the password on each key file. A damaged one only matters if no other can be opened.
    pub fn open(folder: &Path, password: &[u8]) -> Result<Repository, Error> {
        let mut problem = None;
        for name in names(&folder.join("keys"))? {
            let path = folder.join("keys").join(hex(&name));
            let file = read(&path)?;
            if !is_named(&name, &file) {
                problem = Some(Error::damaged(path, Damage::Misnamed));
                continue;
            }
            match open_key_file(password, &file) {
                Ok(keys) => {
                    let repository = Repository { folder: folder.to_path_buf(), keys };
                    repository.check_version()?;
                    return Ok(repository);
                }
                Err(KeyError::Refused) => {}
                Err(KeyError::Malformed) => problem = Some(Error::damaged(path, Damage::Malformed)),
                Err(KeyError::Unsupported) => {
                    let reason = "it asks for another function than scrypt, or for more than 1 GiB of memory";
                    problem = Some(Error::Damaged(path, reason));
                }
            }
        }
        Err(problem.unwrap_or(Error::WrongPassword))
    }

    fn check_version(&self) -> Result<(), Error> {
        // The config is the one file whose name is not its hash.
        let path = self.folder.join("config");
        let text = open_file(&read(&path)?, &self.keys).map_err(|damage| Error::damaged(path.clone(), damage))?;
        match is_known_version(&text) {
            Some(true) => Ok(()),
            Some(false) => Err(Error::UnknownVersion),
            None => Err(Error::damaged(path, Damage::Malformed)),
        }
    }

    /// All snapshots, the oldest first. Fails if one can't be read, and never leaves it out.
    pub fn snapshots(&self) -> Result<Vec<Found>, Error> {
        let mut faults = Vec::new();
        let found = self.readable_snapshots(&mut faults);
        match faults.pop() {
            Some(fault) => Err(fault),
            None => Ok(found),
        }
    }

    pub(crate) fn readable_snapshots(&self, faults: &mut Vec<Error>) -> Vec<Found> {
        let mut found = Vec::new();
        for name in self.names("snapshots", faults) {
            match self.named_file("snapshots", &name, read_snapshot) {
                Ok(snapshot) => found.push(Found { id: hex(&name), snapshot }),
                Err(fault) => faults.push(fault),
            }
        }
        found.sort_by_key(|found| (found.snapshot.time.seconds, found.snapshot.time.nanoseconds));
        found
    }

    /// What all index files say.
    pub(crate) fn index(&self) -> Result<Index, Error> {
        let mut faults = Vec::new();
        let packs = self.readable_packs(&mut faults);
        match faults.pop() {
            Some(fault) => Err(fault),
            None => Ok(Index::new(&packs)),
        }
    }

    pub(crate) fn readable_packs(&self, faults: &mut Vec<Error>) -> Vec<Pack> {
        let mut packs = Vec::new();
        for name in self.names("index", faults) {
            match self.named_file("index", &name, read_index) {
                Ok(more) => packs.extend(more),
                Err(fault) => faults.push(fault),
            }
        }
        packs
    }

    fn names(&self, folder: &str, faults: &mut Vec<Error>) -> Vec<Id> {
        names(&self.folder.join(folder)).unwrap_or_else(|fault| {
            faults.push(fault);
            Vec::new()
        })
    }

    fn named_file<T>(&self, folder: &str, name: &Id, read_text: fn(&[u8]) -> Option<T>) -> Result<T, Error> {
        let path = self.folder.join(folder).join(hex(name));
        let file = read(&path)?;
        if !is_named(name, &file) {
            return Err(Error::damaged(path, Damage::Misnamed));
        }
        let text = open_file(&file, &self.keys).map_err(|damage| Error::damaged(path.clone(), damage))?;
        read_text(&text).ok_or_else(|| Error::damaged(path, Damage::Malformed))
    }

    pub(crate) fn pack_path(&self, pack: &Id) -> PathBuf {
        let name = hex(pack);
        self.folder.join("data").join(&name[..2]).join(&name)
    }
}

/// Reads blobs, and keeps the last pack open, since blobs that belong together often lie side by side.
pub(crate) struct Packs<'a> {
    pub(crate) repository: &'a Repository,
    open: Option<OpenPack>,
}

struct OpenPack {
    id: Id,
    file: File,
    length: u64,
}

impl<'a> Packs<'a> {
    pub(crate) fn new(repository: &'a Repository) -> Packs<'a> {
        Packs { repository, open: None }
    }

    /// The blob, from the first place that has it undamaged.
    pub(crate) fn blob(&mut self, index: &Index, kind: Kind, id: &Id) -> Result<Vec<u8>, Error> {
        let mut error = Error::unlisted(kind, id);
        for place in index.find(kind, id) {
            match self.blob_in(&place.pack, &place.blob) {
                Ok(content) => return Ok(content),
                Err(another) => error = another,
            }
        }
        Err(error)
    }

    pub(crate) fn piece(&mut self, index: &Index, piece: &Piece) -> Result<Vec<u8>, Error> {
        let content = self.blob(index, Kind::Data, &piece.blob)?;
        if content.len() == piece.length as usize { Ok(content) } else { Err(Error::WrongLength(hex(&piece.blob))) }
    }

    pub(crate) fn blob_in(&mut self, pack: &Id, blob: &Blob) -> Result<Vec<u8>, Error> {
        let sealed = self.bytes(pack, blob.offset, blob.length)?;
        open_blob(&blob.id, &sealed, blob.plain_length, &self.repository.keys)
            .map_err(|damage| Error::damaged_blob(self.repository.pack_path(pack), &blob.id, damage))
    }

    pub(crate) fn tree(&mut self, index: &Index, id: &Id) -> Result<Vec<Node>, Error> {
        let text = self.blob(index, Kind::Tree, id)?;
        read_tree(&text).ok_or_else(|| Error::BadTree(hex(id)))
    }

    pub(crate) fn whole(&mut self, pack: &Id) -> Result<Vec<u8>, Error> {
        read(&self.repository.pack_path(pack))
    }

    /// The blobs that the pack's own header names, and the pack's length without the header.
    pub(crate) fn header(&mut self, pack: &Id) -> Result<(Vec<Blob>, u64), Error> {
        let malformed = || Error::damaged(self.repository.pack_path(pack), Damage::Malformed);
        let length = self.open(pack)?.length;
        let end = length.checked_sub(TAIL).ok_or_else(malformed)?;
        let tail = self.bytes(pack, end, TAIL as u32)?;
        let header_length = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
        let start = end.checked_sub(header_length as u64).ok_or_else(malformed)?;
        let sealed = self.bytes(pack, start, header_length)?;
        match open_header(&sealed, &self.repository.keys) {
            Ok(blobs) => Ok((blobs, start)),
            Err(damage) => Err(Error::damaged(self.repository.pack_path(pack), damage)),
        }
    }

    fn bytes(&mut self, pack: &Id, offset: u64, length: u32) -> Result<Vec<u8>, Error> {
        let path = self.repository.pack_path(pack);
        let open = self.open(pack)?;
        // Tested before any memory is taken for it.
        if offset > open.length || length as u64 > open.length - offset {
            return Err(Error::Damaged(path, "it is shorter than its index file says"));
        }
        let mut bytes = vec![0; length as usize];
        match open.file.read_exact_at(&mut bytes, offset) {
            Ok(()) => Ok(bytes),
            Err(error) => Err(Error::File(path, error)),
        }
    }

    fn open(&mut self, pack: &Id) -> Result<&OpenPack, Error> {
        let is_open = match &self.open {
            Some(open) => open.id == *pack,
            None => false,
        };
        if !is_open {
            let path = self.repository.pack_path(pack);
            let opened = File::open(&path).and_then(|file| {
                let length = file.metadata()?.len();
                Ok(OpenPack { id: *pack, file, length })
            });
            self.open = Some(opened.map_err(|error| Error::File(path, error))?);
        }
        Ok(self.open.as_ref().unwrap())
    }
}

/// The names in a folder that are hashes. A backup that was cut off may leave files with other names, and nothing refers to
/// those.
pub(crate) fn names(folder: &Path) -> Result<Vec<Id>, Error> {
    let read = || -> io::Result<Vec<Id>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(folder)? {
            let name = from_hex(entry?.file_name().as_encoded_bytes());
            if let Some(id) = name.and_then(|bytes| <Id>::try_from(bytes.as_slice()).ok()) {
                names.push(id);
            }
        }
        names.sort();
        Ok(names)
    };
    read().map_err(|error| Error::File(folder.to_path_buf(), error))
}

fn read(path: &Path) -> Result<Vec<u8>, Error> {
    fs::read(path).map_err(|error| Error::File(path.to_path_buf(), error))
}
