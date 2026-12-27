//! The repository's folder: opening it, and reading its files and blobs.

use crate::history::mark_from_elsewhere;
use crate::error::{Error, hex};
use crate::open_folder::Identity;
use chunking::Polynomial;
use rattlic_encoding::from_hex;
use json::Value;
use repository::{
    Blob, Damage, Id, Index, KeyError, Keys, Kind, Named, Node, Pack, Piece, Place, Snapshot, Store, find, is_known_version,
    is_named, open_blob, open_header, open_key_file, read_index, read_snapshot,
};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use steps::IndexFile;
use unpacking::open_file;

/// The size of the number at a pack's end, which says how long its header is.
const TAIL: u64 = 4;
const ID_DIGITS: usize = 64;
const O_NONBLOCK: i32 = 0o4000;

pub struct Repository {
    pub(crate) folder: PathBuf,
    pub(crate) keys: Keys,
    /// Set by `Watch`. Whatever reads much looks here, so that a signal need not wait until all is read.
    pub(crate) should_stop: Arc<AtomicBool>,
}

/// A snapshot and the name of its file.
pub struct Found {
    pub id: String,
    pub snapshot: Snapshot,
    /// What it was compared with is not tied to this repository. Only known for one of a whole listing.
    pub from_elsewhere: bool,
}

/// The snapshots that can be read, the oldest first, and what is wrong with the others.
pub struct Snapshots {
    pub found: Vec<Found>,
    /// Those that can't be read have names too, and a name that is cut short must not be taken for another.
    pub ids: Vec<String>,
    /// Files with a name that is given until a file is whole. In a copy that was cut off, one of them may be the last snapshot.
    pub unfinished: Vec<PathBuf>,
    pub faults: Vec<Error>,
}

/// What is asked of a snapshot.
pub(crate) enum Top {
    /// All that the tree has.
    Tree(Id),
    One(Node),
}

impl Repository {
    /// Tries the password on each key file. One that is damaged or has an odd name only matters if no other can be opened.
    pub fn open(folder: &Path, password: &[u8]) -> Result<Repository, Error> {
        let config = folder.join("config");
        if let Err(error) = config.symlink_metadata() {
            let is_missing = error.kind() == io::ErrorKind::NotFound || error.kind() == io::ErrorKind::NotADirectory;
            return Err(if is_missing { Error::NoRepository(folder.to_path_buf()) } else { Error::File(config, error) });
        }

        let keys = names(&folder.join("keys"))?;
        let mut problem = keys.others.into_iter().next().map(Error::OddName);
        if keys.ids.is_empty() {
            return Err(problem.unwrap_or(Error::NoKeys(folder.join("keys"))));
        }
        for name in keys.ids {
            match open_key(&folder.join("keys").join(hex(&name)), password) {
                Ok(Some(keys)) => return Repository::with_key(folder, keys),
                Ok(None) => {}
                Err(error) => problem = Some(error),
            }
        }
        Err(problem.unwrap_or(Error::WrongPassword))
    }

    pub(crate) fn with_key(folder: &Path, keys: Keys) -> Result<Repository, Error> {
        let repository = Repository { folder: folder.to_path_buf(), keys, should_stop: Arc::default() };
        repository.check_version()?;
        Ok(repository)
    }

    /// Never interpret untrusted text as a file name. Use the canonical hex of the parsed id.
    pub(crate) fn snapshot(&self, id: &str) -> Result<Found, Error> {
        let name = from_hex(id.as_bytes()).and_then(|bytes| Id::try_from(bytes.as_slice()).ok())
            .ok_or_else(|| Error::NoSuchSnapshot(crate::quoted(id.as_bytes())))?;
        let snapshot = self.named_file("snapshots", &name, read_snapshot)?;
        Ok(Found { id: hex(&name), snapshot, from_elsewhere: false })
    }

    fn check_version(&self) -> Result<(), Error> {
        let (path, text) = self.config()?;
        match is_known_version(&text) {
            Some(true) => Ok(()),
            Some(false) => Err(Error::UnknownVersion),
            None => Err(Error::damaged(path, Damage::Malformed)),
        }
    }

    /// It decides where files are cut into pieces.
    pub(crate) fn polynomial(&self) -> Result<Polynomial, Error> {
        let (path, text) = self.config()?;
        let config = str::from_utf8(&text).ok().and_then(json::read);
        let digits = config.as_ref().and_then(|config| str::from_utf8(config.member(b"chunker_polynomial")?.as_text()?).ok());
        let polynomial = digits.and_then(|digits| Polynomial::new(u64::from_str_radix(digits, 16).ok()?));
        polynomial.ok_or(Error::Damaged(path, "its `chunker_polynomial` is none that restic makes"))
    }

    /// The config is the one file whose name is not its hash.
    fn config(&self) -> Result<(PathBuf, Vec<u8>), Error> {
        let path = self.folder.join("config");
        let text = open_file(&read(&path)?, &self.keys).map_err(|damage| Error::damaged(path.clone(), damage))?;
        Ok((path, text))
    }

    pub fn snapshots(&self) -> Snapshots {
        self.listed_snapshots().0
    }

    /// Also gives every name in the folder as it was listed. A removal goes on only while another listing gives the same.
    pub(crate) fn listed_snapshots(&self) -> (Snapshots, Names) {
        let mut faults = Vec::new();
        let mut found = Vec::new();
        let listing = names(&self.folder.join("snapshots")).unwrap_or_else(|fault| {
            faults.push(fault);
            Names::default()
        });
        faults.extend(listing.others.iter().cloned().map(Error::OddName));
        let ids = listing.ids.iter().map(|name| hex(name)).collect();
        for id in &listing.ids {
            match self.open_snapshot(id) {
                Ok((name, snapshot)) => found.push(Found { id: hex(&name), snapshot, from_elsewhere: false }),
                Err(fault) => faults.push(fault),
            }
        }
        found.sort_by_key(|found| (found.snapshot.time.seconds, found.snapshot.time.nanoseconds));
        mark_from_elsewhere(&mut found, &listing.ids);
        let mut unfinished = listing.unfinished.clone();
        unfinished.extend(listing.left_behind.iter().cloned());
        unfinished.sort();
        (Snapshots { found, ids, unfinished, faults }, listing)
    }

    /// Keep the name used to open each file beside its answer.
    pub(crate) fn open_snapshot(&self, name: &Id) -> Result<(Id, Snapshot), Error> {
        self.named_file("snapshots", name, read_snapshot).map(|snapshot| (*name, snapshot))
    }

    pub(crate) fn snapshot_names(&self) -> Result<Names, Error> {
        names(&self.folder.join("snapshots"))
    }

    /// What this path of the snapshot leads to. An empty one, or `/`, is that of all.
    pub(crate) fn top(&self, found: &Found, path: &Path, index: &Index) -> Result<Top, Error> {
        let bytes = path.as_os_str().as_bytes();
        let names: Vec<Vec<u8>> = bytes.split(|byte| *byte == b'/').filter(|name| !name.is_empty()).map(<[u8]>::to_vec).collect();
        let tree = found.snapshot.tree;
        if names.is_empty() {
            return Ok(Top::Tree(tree));
        }
        match find(&mut Packs::new(self), index, &tree, &names)? {
            Some(node) => Ok(Top::One(node)),
            None => Err(Error::NoSuchPath(path.to_path_buf())),
        }
    }

    /// The names of all snapshots and index files. If they differ later, another program added or removed something.
    pub(crate) fn listing(&self) -> Vec<Id> {
        let mut listing = self.names("snapshots", &mut Vec::new()).ids;
        listing.extend(self.names("index", &mut Vec::new()).ids);
        listing
    }

    /// The folders that the repository's files lie in. Each may be a link to another place.
    pub(crate) fn folders(&self) -> Result<BTreeSet<Identity>, Error> {
        let mut paths = vec![self.folder.clone()];
        paths.extend(["data", "index", "keys", "locks", "snapshots"].map(|name| self.folder.join(name)));
        let data = self.folder.join("data");
        let packs = fs::read_dir(&data).and_then(|entries| entries.map(|entry| Ok(entry?.path())).collect::<io::Result<Vec<_>>>());
        // A copy of an unused repository may have left out every empty folder.
        match packs {
            Ok(entries) => paths.extend(entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::File(data, error)),
        }
        let mut folders = BTreeSet::new();
        for path in paths {
            match fs::metadata(&path) {
                Ok(metadata) => folders.insert(Identity::of(&metadata)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(Error::File(path, error)),
            };
        }
        Ok(folders)
    }

    /// Key files that don't have the hash that is their name.
    pub(crate) fn check_keys(&self, faults: &mut Vec<Error>) {
        for name in self.names("keys", faults).ids {
            let path = self.folder.join("keys").join(hex(&name));
            match read(&path) {
                Ok(file) if is_named(&name, &file) => {}
                Ok(_) => faults.push(Error::damaged(path, Damage::Misnamed)),
                Err(fault) => faults.push(fault),
            }
        }
    }

    pub(crate) fn go_on(&self) -> Result<(), Error> {
        if self.should_stop.load(Ordering::Relaxed) { Err(Error::Interrupted) } else { Ok(()) }
    }

    /// Unlike `readable_packs`, this fails if one of them can't be read, or says something that would be lost if it were written anew.
    pub(crate) fn index_files(&self) -> Result<Vec<IndexFile>, Error> {
        let names = names(&self.folder.join("index"))?;
        if let Some(name) = names.others.into_iter().next() {
            return Err(Error::OddName(name));
        }
        let read = |id| match self.named_file("index", &id, read_whole_index)? {
            (packs, true) => Ok(IndexFile { id, packs }),
            (_, false) => Err(Error::MoreInIndex(self.folder.join("index").join(hex(&id)))),
        };
        names.ids.into_iter().map(read).collect()
    }

    pub(crate) fn readable_packs(&self, faults: &mut Vec<Error>) -> Vec<Pack> {
        let mut packs = Vec::new();
        for name in self.names("index", faults).ids {
            match self.named_file("index", &name, read_index) {
                Ok(more) => packs.extend(more),
                Err(fault) => faults.push(fault),
            }
        }
        packs
    }

    /// The names in this folder. Each of the others is a fault, since a file that lost its name is one that nobody finds.
    fn names(&self, folder: &str, faults: &mut Vec<Error>) -> Names {
        let mut names = names(&self.folder.join(folder)).unwrap_or_else(|fault| {
            faults.push(fault);
            Names::default()
        });
        faults.extend(names.others.drain(..).map(Error::OddName));
        names
    }

    fn named_file<T>(&self, folder: &str, name: &Id, read_text: fn(&[u8]) -> Option<T>) -> Result<T, Error> {
        self.go_on()?;
        let path = self.folder.join(folder).join(hex(name));
        let file = read_listed(&path)?;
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

/// The packs, and whether that is all it says. rustic adds which packs it is about to remove. `supersedes` is of old and means nothing.
fn read_whole_index(text: &[u8]) -> Option<(Vec<Pack>, bool)> {
    let packs = read_index(text)?;
    let file = json::read(str::from_utf8(text).ok()?)?;
    let has_known = |blob| has_only(blob, &[b"id", b"type", b"offset", b"length", b"uncompressed_length"]);
    let is_known = |pack| has_only(pack, &[b"id", b"blobs"]) && items(pack, b"blobs").iter().all(has_known);
    let is_all = has_only(&file, &[b"packs", b"supersedes"]) && items(&file, b"packs").iter().all(is_known);
    Some((packs, is_all))
}

fn has_only(object: &Value, names: &[&[u8]]) -> bool {
    matches!(object, Value::Object(members) if members.iter().all(|member| names.contains(&member.name.as_slice())))
}

fn items<'a>(object: &'a Value, name: &[u8]) -> &'a [Value] {
    match object.member(name) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// The keys that the password gets from this key file. `None` if it is not the file's password. The file may not have the
/// hash that is its name, since keys that can be opened are the right ones, whatever else in it is damaged.
fn open_key(path: &Path, password: &[u8]) -> Result<Option<Keys>, Error> {
    match open_key_file(password, &read(path)?) {
        Ok(keys) => Ok(Some(keys)),
        Err(KeyError::Refused) => Ok(None),
        Err(KeyError::Malformed) => Err(Error::damaged(path.to_path_buf(), Damage::Malformed)),
        Err(KeyError::Unsupported) => {
            let reason = "it asks for another function than scrypt, for more than 1 GiB of memory, or for too much work. \
                If this is your restic key, use restic to open the repository";
            Err(Error::Damaged(path.to_path_buf(), reason))
        }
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

    pub(crate) fn piece(&mut self, index: &Index, piece: &Piece) -> Result<Named, Error> {
        Ok(open_blob(self, index, Kind::Data, &piece.blob)?)
    }

    pub(crate) fn blob_in(&mut self, pack: &Id, blob: &Blob) -> Result<Named, Error> {
        let sealed = self.bytes(pack, blob.offset, blob.length)?;
        unpacking::open_blob(&blob.id, &sealed, blob.plain_length, &self.repository.keys)
            .map_err(|damage| Error::damaged_blob(self.repository.pack_path(pack), &blob.id, damage))
    }

    pub(crate) fn whole(&mut self, pack: &Id) -> Result<Vec<u8>, Error> {
        read_listed(&self.repository.pack_path(pack))
    }

    /// The blobs that the pack's own header names, and from where to where that lies in the pack.
    pub(crate) fn header(&mut self, pack: &Id) -> Result<(Vec<Blob>, Range<u64>), Error> {
        self.header_after(pack, 0)
    }

    /// A damaged length field must not direct a metadata lookup into indexed file contents.
    pub(crate) fn header_after(&mut self, pack: &Id, minimum: u64) -> Result<(Vec<Blob>, Range<u64>), Error> {
        let malformed = || Error::damaged(self.repository.pack_path(pack), Damage::Malformed);
        let length = self.open_pack(pack)?.length;
        let end = length.checked_sub(TAIL).filter(|n| *n >= minimum).ok_or_else(malformed)?;
        let tail = self.bytes(pack, end, TAIL as u32)?;
        let header_length = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
        let start = end.checked_sub(header_length as u64).filter(|n| *n >= minimum).ok_or_else(malformed)?;
        let sealed = self.bytes(pack, start, header_length)?;
        match open_header(&sealed, &self.repository.keys) {
            Ok(blobs) => Ok((blobs, start..end)),
            Err(damage) => Err(Error::damaged(self.repository.pack_path(pack), damage)),
        }
    }

    fn bytes(&mut self, pack: &Id, offset: u64, length: u32) -> Result<Vec<u8>, Error> {
        let path = self.repository.pack_path(pack);
        let open = self.open_pack(pack)?;
        // Tested before any memory is taken for it.
        if offset > open.length || length as u64 > open.length - offset {
            return Err(Error::Damaged(path, "it is shorter than its index file says"));
        }
        let read = || {
            let mut bytes = with_room(length as u64)?;
            bytes.resize(length as usize, 0);
            open.file.read_exact_at(&mut bytes, offset)?;
            Ok(bytes)
        };
        read().map_err(|error| Error::File(path, error))
    }

    /// Reject an unreadable pack or missing blob bytes without loading the data.
    pub(crate) fn check_pack_length(&mut self, pack: &Pack) -> Result<(), Error> {
        let length = self.open_pack(&pack.id)?.length;
        if pack.blobs.iter().any(|blob| blob.offset > length || blob.length as u64 > length - blob.offset) {
            return Err(Error::Damaged(self.repository.pack_path(&pack.id), "it is shorter than its index file says"));
        }
        Ok(())
    }

    fn open_pack(&mut self, pack: &Id) -> Result<&OpenPack, Error> {
        self.repository.go_on()?;
        let is_open = match &self.open {
            Some(open) => open.id == *pack,
            None => false,
        };
        if !is_open {
            let path = self.repository.pack_path(pack);
            let opened = open_file_at(&path).and_then(|file| {
                let length = file.metadata()?.len();
                Ok(OpenPack { id: *pack, file, length })
            });
            self.open = Some(opened.map_err(|error| gone_or_failed(path, error))?);
        }
        Ok(self.open.as_ref().unwrap())
    }
}

impl Store for Packs<'_> {
    type Error = Error;

    fn open(&mut self, place: &Place) -> Result<Named, Error> {
        self.blob_in(&place.pack, &place.blob)
    }
}

/// What the files in a folder are called.
#[derive(Default)]
pub(crate) struct Names {
    pub(crate) ids: Vec<Id>,
    /// An id and what stands behind it until the file is whole. A backup or a copy that was cut off leaves them.
    pub(crate) unfinished: Vec<PathBuf>,
    /// The same from a program of this kind. It has not said "complete" before the file got its name, so it is no snapshot.
    pub(crate) left_behind: Vec<PathBuf>,
    pub(crate) others: Vec<PathBuf>,
}

impl Names {
    pub(crate) fn same_other_names(&self, other: &Self) -> bool {
        self.unfinished == other.unfinished && self.left_behind == other.left_behind && self.others == other.others
    }
}

impl PartialEq for Names {
    fn eq(&self, other: &Self) -> bool {
        steps::same_snapshots(&self.ids, &other.ids) && self.same_other_names(other)
    }
}

/// What restic, its server and rclone put behind an id until a file is whole.
const TEMPORARY: [&[u8]; 4] = [b"-tmp-", b"-restic-temp-", b".rest-server-temp", b".partial"];

/// Behind an id and `-tmp-`, `save` puts 16 hexadecimal digits, and restic a decimal number with at most 10.
fn is_from_here(end: &[u8]) -> bool {
    end.strip_prefix(b"-tmp-").is_some_and(|random| random.len() == 16 && from_hex(random).is_some())
}

pub(crate) fn names(folder: &Path) -> Result<Names, Error> {
    let read = || -> io::Result<Names> {
        let mut names = Names::default();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let (start, end) = name.as_encoded_bytes().split_at_checked(ID_DIGITS).unwrap_or_default();
            match from_hex(start).and_then(|bytes| <Id>::try_from(bytes.as_slice()).ok()) {
                Some(id) if end.is_empty() => names.ids.push(id),
                Some(_) if is_from_here(end) => names.left_behind.push(entry.path()),
                Some(_) if TEMPORARY.iter().any(|temporary| end.starts_with(temporary)) => names.unfinished.push(entry.path()),
                _ => names.others.push(entry.path()),
            }
        }
        names.ids.sort();
        // A repeated entry must not count as another snapshot for --keep-last.
        names.ids.dedup();
        names.unfinished.sort();
        names.left_behind.sort();
        names.others.sort();
        Ok(names)
    };
    read().map_err(|error| Error::File(folder.to_path_buf(), error))
}

/// A file that a folder or an index file has just named.
fn read_listed(path: &Path) -> Result<Vec<u8>, Error> {
    read(path).map_err(|error| match error {
        Error::File(path, error) => gone_or_failed(path, error),
        other => other,
    })
}

fn gone_or_failed(path: PathBuf, error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound { Error::Gone(path) } else { Error::File(path, error) }
}

/// The whole file. How large it is, is read first, so that a file that grows does not fill the memory.
pub(crate) fn read(path: &Path) -> Result<Vec<u8>, Error> {
    let read = || {
        let file = open_file_at(path)?;
        let length = file.metadata()?.len();
        let mut bytes = with_room(length)?;
        file.take(length).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    read().map_err(|error| Error::File(path.to_path_buf(), error))
}

/// Does not wait, as opening a pipe would, and gives nothing but a file.
fn open_file_at(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path)?;
    if file.metadata()?.is_file() { Ok(file) } else { Err(io::Error::other("it is no regular file")) }
}

/// An empty list that can take so many bytes.
fn with_room(length: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let is_there = usize::try_from(length).is_ok_and(|length| bytes.try_reserve_exact(length).is_ok());
    if is_there { Ok(bytes) } else { Err(io::Error::other(format!("there is not enough memory for {length} bytes of it"))) }
}
